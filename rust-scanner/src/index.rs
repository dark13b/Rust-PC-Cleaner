use crate::mft::{
    is_cloud_placeholder, is_recycle_bin_path, is_reparse_point, unix_now_secs, MftEntry,
    MftScanResult, UsnDelta, NTFS_ROOT_FRN,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
#[cfg(test)]
use std::ops::Index;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const INDEX_MAGIC: &[u8; 4] = b"ATLX";
const LEGACY_INDEX_VERSION: u32 = 1;
pub const INDEX_VERSION: u32 = 2;
/// Hard upper bound on decompressed LZ4 index size (512 MiB) to prevent OOM on
/// corrupted or maliciously crafted index headers.
pub const MAX_INDEX_DECOMPRESSED_BYTES: usize = 512 * 1024 * 1024;
static IDX_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Decompresses a size-prepended LZ4 index payload while strictly enforcing `max_bytes`.
pub fn decompress_index_bounded(compressed: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    if compressed.len() < 4 {
        return Err("corrupted LZ4 index: payload shorter than 4-byte size header".to_string());
    }
    let declared_size =
        u32::from_le_bytes([compressed[0], compressed[1], compressed[2], compressed[3]]) as usize;
    if declared_size > max_bytes {
        return Err(format!(
            "LZ4 index declared decompressed size ({} bytes) exceeds safety cap ({} bytes)",
            declared_size, max_bytes
        ));
    }
    lz4_flex::decompress(&compressed[4..], declared_size)
        .map_err(|e| format!("failed to decompress LZ4 index: {}", e))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedEntry {
    pub frn: u64,
    pub parent_frn: u64,
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub attributes: u32,
    pub allocated_size: u64,
    pub mtime: u64,
    pub ctime: u64,
    pub in_recycle_bin: bool,
}

impl From<&MftEntry> for IndexedEntry {
    fn from(e: &MftEntry) -> Self {
        Self {
            frn: e.frn,
            parent_frn: e.parent_frn,
            name: e.name.clone(),
            path: e.path.clone(),
            is_dir: e.is_dir,
            attributes: e.attributes,
            allocated_size: e.allocated_size,
            mtime: e.mtime,
            ctime: e.ctime,
            in_recycle_bin: e.in_recycle_bin,
        }
    }
}

const ENTRY_SHARD_BITS: u32 = 8;
const ENTRY_SHARDS: usize = 1 << ENTRY_SHARD_BITS;
type EntryShard = HashMap<u64, IndexedEntry>;

/// Snapshot storage keyed by NTFS file reference number. Cloning shares the
/// shard table; the first write copies that table and only the affected shards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeEntries {
    shards: Arc<[Arc<EntryShard>; ENTRY_SHARDS]>,
    len: usize,
}

impl Default for VolumeEntries {
    fn default() -> Self {
        Self::with_capacity(0)
    }
}

impl VolumeEntries {
    fn with_capacity(capacity: usize) -> Self {
        let capacity = capacity / ENTRY_SHARDS;
        let empty = Arc::new(EntryShard::new());
        Self {
            shards: Arc::new(std::array::from_fn(|_| {
                if capacity == 0 {
                    empty.clone()
                } else {
                    Arc::new(EntryShard::with_capacity(capacity))
                }
            })),
            len: 0,
        }
    }

    fn shard(frn: u64) -> usize {
        // Multiplication spreads sequential FRNs and common strides across shards.
        (frn.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - ENTRY_SHARD_BITS)) as usize
    }

    fn shard_mut(&mut self, shard: usize) -> &mut EntryShard {
        Arc::make_mut(&mut Arc::make_mut(&mut self.shards)[shard])
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, frn: &u64) -> Option<&IndexedEntry> {
        self.shards[Self::shard(*frn)].get(frn)
    }

    pub fn get_mut(&mut self, frn: &u64) -> Option<&mut IndexedEntry> {
        self.get(frn)?;
        self.shard_mut(Self::shard(*frn)).get_mut(frn)
    }

    pub fn contains_key(&self, frn: &u64) -> bool {
        self.get(frn).is_some()
    }

    pub fn insert(&mut self, frn: u64, entry: IndexedEntry) -> Option<IndexedEntry> {
        let previous = self.shard_mut(Self::shard(frn)).insert(frn, entry);
        self.len += usize::from(previous.is_none());
        previous
    }

    pub fn remove(&mut self, frn: &u64) -> Option<IndexedEntry> {
        self.get(frn)?;
        let previous = self.shard_mut(Self::shard(*frn)).remove(frn);
        self.len -= usize::from(previous.is_some());
        previous
    }

    pub fn iter(&self) -> impl Iterator<Item = (&u64, &IndexedEntry)> {
        self.shards.iter().flat_map(|shard| shard.iter())
    }

    pub fn values(&self) -> impl Iterator<Item = &IndexedEntry> {
        self.shards.iter().flat_map(|shard| shard.values())
    }

    pub(crate) fn par_values(&self) -> impl rayon::iter::ParallelIterator<Item = &IndexedEntry> {
        use rayon::prelude::*;

        self.shards.par_iter().flat_map_iter(|shard| shard.values())
    }

    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut IndexedEntry> {
        Arc::make_mut(&mut self.shards)
            .iter_mut()
            .filter(|shard| !shard.is_empty())
            .flat_map(|shard| Arc::make_mut(shard).values_mut())
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&u64, &IndexedEntry) -> bool) {
        for shard in Arc::make_mut(&mut self.shards).iter_mut() {
            let before = shard.len();
            if before > 0 {
                Arc::make_mut(shard).retain(|frn, entry| keep(frn, entry));
                self.len -= before - shard.len();
            }
        }
    }
}

#[cfg(test)]
impl Index<&u64> for VolumeEntries {
    type Output = IndexedEntry;

    fn index(&self, frn: &u64) -> &Self::Output {
        self.get(frn).expect("indexed FRN is missing")
    }
}

impl FromIterator<(u64, IndexedEntry)> for VolumeEntries {
    fn from_iter<T: IntoIterator<Item = (u64, IndexedEntry)>>(iter: T) -> Self {
        let iter = iter.into_iter();
        let mut entries = Self::with_capacity(iter.size_hint().0);
        for (frn, entry) in iter {
            entries.insert(frn, entry);
        }
        entries
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderSizeDelta {
    pub folder: String,
    pub delta_bytes: i64,
    pub new_total_bytes: u64,
    pub files_delta: i64,
    pub timestamp: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexChildEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub file_count: u64,
    pub mtime: u64,
}

#[derive(Clone, Debug, Default)]
pub struct DeltaApplySummary {
    pub applied_deltas: usize,
    pub created: usize,
    pub updated: usize,
    pub deleted: usize,
    pub skipped_cloud: usize,
    pub skipped_reparse: usize,
    pub folder_deltas: Vec<FolderSizeDelta>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeIndex {
    pub version: u32,
    pub volume_serial: u32,
    pub journal_id: u64,
    pub last_usn: i64,
    pub drive_root: String,
    pub updated_at_unix: u64,
    pub entries: VolumeEntries,
}

impl VolumeIndex {
    pub fn from_mft_scan(scan: &MftScanResult) -> Self {
        let mut entries = VolumeEntries::with_capacity(scan.entries.len());
        for e in &scan.entries {
            entries.insert(e.frn, IndexedEntry::from(e));
        }
        Self {
            version: INDEX_VERSION,
            volume_serial: scan.volume.volume_serial,
            journal_id: scan.journal.journal_id,
            last_usn: scan.journal.next_usn,
            drive_root: scan.volume.root_path.clone(),
            updated_at_unix: unix_now_secs(),
            entries,
        }
    }

    pub fn index_file_path(data_dir: &Path, volume_serial: u32, journal_id: u64) -> PathBuf {
        data_dir.join("indexes").join(format!(
            "vol_{:08x}_usn_{:016x}.idx.lz4",
            volume_serial, journal_id
        ))
    }

    /// Computes the exact serialized byte length of `encode_binary()`.
    pub fn encoded_byte_len(&self) -> usize {
        let mut len = 4 + 4 + 4 + 8 + 8 + 8 + 4 + self.drive_root.len() + 8;
        for entry in self.entries.values() {
            len += 8 + 8 + 1 + 4 + 8 + 8 + 8 + 4 + entry.name.len() + 4 + entry.path.len();
        }
        if self.version == INDEX_VERSION {
            len += 32;
        }
        len
    }

    /// Serializes the index into a compact little-endian binary format.
    pub fn encode_binary(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(self.encoded_byte_len());
        buf.extend_from_slice(INDEX_MAGIC);
        buf.extend_from_slice(&self.version.to_le_bytes());
        buf.extend_from_slice(&self.volume_serial.to_le_bytes());
        buf.extend_from_slice(&self.journal_id.to_le_bytes());
        buf.extend_from_slice(&self.last_usn.to_le_bytes());
        buf.extend_from_slice(&self.updated_at_unix.to_le_bytes());
        write_str(&mut buf, &self.drive_root);

        buf.extend_from_slice(&(self.entries.len() as u64).to_le_bytes());
        for entry in self.entries.values() {
            buf.extend_from_slice(&entry.frn.to_le_bytes());
            buf.extend_from_slice(&entry.parent_frn.to_le_bytes());
            let flags: u8 = (u8::from(entry.is_dir)) | (u8::from(entry.in_recycle_bin) << 1);
            buf.push(flags);
            buf.extend_from_slice(&entry.attributes.to_le_bytes());
            buf.extend_from_slice(&entry.allocated_size.to_le_bytes());
            buf.extend_from_slice(&entry.mtime.to_le_bytes());
            buf.extend_from_slice(&entry.ctime.to_le_bytes());
            write_str(&mut buf, &entry.name);
            write_str(&mut buf, &entry.path);
        }
        if self.version == INDEX_VERSION {
            let checksum = blake3::hash(&buf);
            buf.extend_from_slice(checksum.as_bytes());
        }
        buf
    }

    /// Order-independent BLAKE3 digest of all indexed entries (used to verify
    /// compaction and move-burst equivalence against a fresh rebuild).
    pub fn content_hash(&self) -> String {
        let mut entries: Vec<&IndexedEntry> = self.entries.values().collect();
        entries.sort_unstable_by_key(|e| e.frn);
        let mut hasher = blake3::Hasher::new();
        hasher.update(self.drive_root.as_bytes());
        hasher.update(&self.volume_serial.to_le_bytes());
        hasher.update(&self.journal_id.to_le_bytes());
        hasher.update(&self.last_usn.to_le_bytes());
        hasher.update(&(entries.len() as u64).to_le_bytes());
        for e in entries {
            hasher.update(&e.frn.to_le_bytes());
            hasher.update(&e.parent_frn.to_le_bytes());
            hasher.update(&[u8::from(e.is_dir), u8::from(e.in_recycle_bin)]);
            hasher.update(&e.allocated_size.to_le_bytes());
            hasher.update(&(e.name.len() as u32).to_le_bytes());
            hasher.update(e.name.as_bytes());
            hasher.update(&(e.path.len() as u32).to_le_bytes());
            hasher.update(e.path.as_bytes());
        }
        hasher.finalize().to_hex().to_string()
    }

    /// Deserializes from compact little-endian binary bytes.
    pub fn decode_binary(bytes: &[u8]) -> Result<Self, String> {
        let mut header = Cursor::new(bytes);
        if header.read_bytes(4)? != INDEX_MAGIC {
            return Err("invalid ATLAS index magic header".to_string());
        }
        let version = header.read_u32()?;
        let data = match version {
            INDEX_VERSION => {
                let end = bytes
                    .len()
                    .checked_sub(32)
                    .ok_or("index checksum missing")?;
                let (data, checksum) = bytes.split_at(end);
                if blake3::hash(data).as_bytes().as_slice() != checksum {
                    return Err("index checksum mismatch".to_string());
                }
                data
            }
            LEGACY_INDEX_VERSION => {
                return Err(
                    "unsigned legacy ATLAS index v1 rejected; rebuild MFT baseline".to_string(),
                )
            }
            _ => return Err(format!("unsupported ATLAS index version {}", version)),
        };
        let mut cur = Cursor::new(data);
        cur.read_bytes(8)?;
        let volume_serial = cur.read_u32()?;
        let journal_id = cur.read_u64()?;
        let last_usn = cur.read_i64()?;
        let updated_at_unix = cur.read_u64()?;
        let drive_root = cur.read_str()?;
        let count = usize::try_from(cur.read_u64()?).map_err(|_| "invalid index record count")?;
        // Each serialized record takes at least 53 bytes before its name and path.
        if count > data.len().saturating_sub(cur.pos) / 53 {
            return Err("invalid ATLAS index record count".to_string());
        }

        let mut entries = VolumeEntries::with_capacity(count.min(1_000_000));
        for _ in 0..count {
            let frn = cur.read_u64()?;
            let parent_frn = cur.read_u64()?;
            let flags = cur.read_u8()?;
            let is_dir = (flags & 1) != 0;
            let in_recycle_bin = (flags & 2) != 0;
            let attributes = cur.read_u32()?;
            let allocated_size = cur.read_u64()?;
            let mtime = cur.read_u64()?;
            let ctime = cur.read_u64()?;
            let name = cur.read_str()?;
            let path = cur.read_str()?;
            if entries
                .insert(
                    frn,
                    IndexedEntry {
                        frn,
                        parent_frn,
                        name,
                        path,
                        is_dir,
                        attributes,
                        allocated_size,
                        mtime,
                        ctime,
                        in_recycle_bin,
                    },
                )
                .is_some()
            {
                return Err("duplicate ATLAS index record".to_string());
            }
        }
        if cur.pos != data.len() {
            return Err("unexpected data after ATLAS index records".to_string());
        }

        Ok(Self {
            version,
            volume_serial,
            journal_id,
            last_usn,
            drive_root,
            updated_at_unix,
            entries,
        })
    }

    /// Persists the index atomically as LZ4-compressed binary in `<data_dir>/indexes/`.
    pub fn save(&self, data_dir: &Path) -> Result<PathBuf, String> {
        self.save_with_stats(data_dir).map(|(path, _)| path)
    }

    /// Persists the index atomically and returns `(path, compressed_bytes_written)`.
    /// Drops the raw encoding buffer before flushing chunks to disk to bound peak memory.
    pub fn save_with_stats(&self, data_dir: &Path) -> Result<(PathBuf, u64), String> {
        let target = Self::index_file_path(data_dir, self.volume_serial, self.journal_id);
        let bytes = self.save_to_path_with_stats(&target)?;
        Ok((target, bytes))
    }

    /// Persists the index atomically to an explicit path, returning compressed bytes written.
    pub fn save_to_path_with_stats(&self, target: &Path) -> Result<u64, String> {
        let parent = target
            .parent()
            .ok_or_else(|| "index path has no parent directory".to_string())?;
        fs::create_dir_all(parent).map_err(|e| format!("failed to create indexes dir: {}", e))?;

        let raw_len = self.encoded_byte_len();
        if raw_len > MAX_INDEX_DECOMPRESSED_BYTES {
            return Err("index exceeds the supported checkpoint size".into());
        }
        let raw = self.encode_binary();
        let compressed = lz4_flex::compress_prepend_size(&raw);
        drop(raw);

        let seq = IDX_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(
            ".vol_{:08x}_{}_{}.idx.tmp",
            self.volume_serial,
            std::process::id(),
            seq
        ));

        let write_bytes = compressed.len() as u64;
        let write_res = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            // Stream in 1 MiB chunks to avoid large single kernel write buffers.
            for chunk in compressed.chunks(1024 * 1024) {
                f.write_all(chunk)?;
            }
            f.flush()?;
            f.sync_all()?;
            Ok(())
        })();
        drop(compressed);
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(format!("failed to write temp index: {}", e));
        }

        if let Err(e) = crate::paths::atomic_replace_file(&tmp, target) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("failed to commit index file atomically: {}", e));
        }

        Ok(write_bytes)
    }

    /// Loads the LZ4-compressed binary index keyed by `(volume_serial, journal_id)`.
    /// Returns `Ok(None)` if no index exists for that exact volume + journal ID.
    pub fn load(
        data_dir: &Path,
        volume_serial: u32,
        journal_id: u64,
    ) -> Result<Option<Self>, String> {
        let target = Self::index_file_path(data_dir, volume_serial, journal_id);
        if !target.exists() {
            return Ok(None);
        }
        let compressed =
            fs::read(&target).map_err(|e| format!("failed to read index file: {}", e))?;
        let raw = decompress_index_bounded(&compressed, MAX_INDEX_DECOMPRESSED_BYTES)?;
        let idx = Self::decode_binary(&raw)?;
        if idx.volume_serial != volume_serial || idx.journal_id != journal_id {
            return Ok(None);
        }
        Ok(Some(idx))
    }

    /// Resolves the full path for a record with `(parent_frn, name)` using existing directory entries.
    fn resolve_path_for(&self, parent_frn: u64, name: &str) -> Option<String> {
        let root_trimmed = self.drive_root.trim_end_matches('\\');
        if parent_frn == NTFS_ROOT_FRN {
            return Some(format!("{}\\{}", root_trimmed, name));
        }
        if let Some(parent) = self.entries.get(&parent_frn) {
            let p = parent.path.trim_end_matches('\\');
            return Some(format!("{}\\{}", p, name));
        }
        None
    }

    /// Applies incremental USN deltas to this index and computes per-folder size deltas.
    pub fn apply_deltas(
        &mut self,
        deltas: &[UsnDelta],
        new_usn: i64,
        resolve_meta: impl Fn(&Path, u32) -> Option<(u64, u64, u64)>,
    ) -> DeltaApplySummary {
        let mut summary = DeltaApplySummary::default();
        let mut folder_delta_map: HashMap<String, (i128, i64)> = HashMap::new();

        for d in deltas {
            summary.applied_deltas += 1;

            if d.is_deleted {
                if let Some(old) = self.entries.remove(&d.frn) {
                    summary.deleted += 1;
                    if !old.is_dir && !old.in_recycle_bin {
                        if let Some(parent_path) = Path::new(&old.path).parent() {
                            let key = parent_path.to_string_lossy().to_string();
                            let acc = folder_delta_map.entry(key).or_insert((0, 0));
                            acc.0 -= i128::from(old.allocated_size);
                            acc.1 = acc.1.saturating_sub(1);
                        }
                    }
                }
                continue;
            }

            if is_reparse_point(d.attributes) {
                summary.skipped_reparse += 1;
                continue;
            }
            if !d.is_dir && is_cloud_placeholder(d.attributes) {
                summary.skipped_cloud += 1;
                continue;
            }

            let Some(new_path) = self.resolve_path_for(d.parent_frn, &d.name) else {
                continue;
            };
            let in_recycle_bin = is_recycle_bin_path(&new_path.to_lowercase());

            let (new_size, new_mtime, new_ctime) = if d.is_dir {
                (0, 0, 0)
            } else {
                resolve_meta(Path::new(&new_path), d.attributes).unwrap_or((0, 0, 0))
            };

            let old_opt = self.entries.get(&d.frn).cloned();
            match old_opt {
                Some(old) => {
                    summary.updated += 1;
                    if !old.is_dir && !old.in_recycle_bin {
                        if let Some(old_parent) = Path::new(&old.path).parent() {
                            let key = old_parent.to_string_lossy().to_string();
                            let acc = folder_delta_map.entry(key).or_insert((0, 0));
                            acc.0 -= i128::from(old.allocated_size);
                            acc.1 = acc.1.saturating_sub(1);
                        }
                    }
                    if !d.is_dir && !in_recycle_bin {
                        if let Some(new_parent) = Path::new(&new_path).parent() {
                            let key = new_parent.to_string_lossy().to_string();
                            let acc = folder_delta_map.entry(key).or_insert((0, 0));
                            acc.0 += i128::from(new_size);
                            acc.1 = acc.1.saturating_add(1);
                        }
                    }
                }
                None => {
                    summary.created += 1;
                    if !d.is_dir && !in_recycle_bin {
                        if let Some(new_parent) = Path::new(&new_path).parent() {
                            let key = new_parent.to_string_lossy().to_string();
                            let acc = folder_delta_map.entry(key).or_insert((0, 0));
                            acc.0 += i128::from(new_size);
                            acc.1 = acc.1.saturating_add(1);
                        }
                    }
                }
            }

            self.entries.insert(
                d.frn,
                IndexedEntry {
                    frn: d.frn,
                    parent_frn: d.parent_frn,
                    name: d.name.clone(),
                    path: new_path,
                    is_dir: d.is_dir,
                    attributes: d.attributes,
                    allocated_size: new_size,
                    mtime: new_mtime,
                    ctime: new_ctime,
                    in_recycle_bin,
                },
            );
        }

        if new_usn > self.last_usn {
            self.last_usn = new_usn;
        }
        self.updated_at_unix = unix_now_secs();

        // Compute updated folder totals for changed folders
        if !folder_delta_map.is_empty() {
            let mut folder_totals: HashMap<String, u64> = HashMap::new();
            for e in self.entries.values() {
                if !e.is_dir && !e.in_recycle_bin {
                    if let Some(parent) = Path::new(&e.path).parent() {
                        let key = parent.to_string_lossy().to_string();
                        if folder_delta_map.contains_key(&key) {
                            *folder_totals.entry(key).or_insert(0) += e.allocated_size;
                        }
                    }
                }
            }

            let now_iso = Utc::now().to_rfc3339();
            for (folder, (delta_bytes, files_delta)) in folder_delta_map {
                if delta_bytes != 0 || files_delta != 0 {
                    let new_total_bytes = folder_totals.get(&folder).copied().unwrap_or(0);
                    let clamped_delta =
                        delta_bytes.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
                    summary.folder_deltas.push(FolderSizeDelta {
                        folder,
                        delta_bytes: clamped_delta,
                        new_total_bytes,
                        files_delta,
                        timestamp: now_iso.clone(),
                    });
                }
            }
            summary
                .folder_deltas
                .sort_by_key(|a| std::cmp::Reverse(a.delta_bytes.unsigned_abs()));
        }

        summary
    }

    /// Loads an LZ4-compressed binary index directly from a file path.
    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let compressed = fs::read(path).map_err(|e| format!("failed to read index file: {}", e))?;
        let raw = decompress_index_bounded(&compressed, MAX_INDEX_DECOMPRESSED_BYTES)?;
        Self::decode_binary(&raw)
    }

    /// Lists all `*.idx.lz4` index files in `<data_dir>/indexes`, newest modified first.
    pub fn list_index_files(data_dir: &Path) -> Vec<PathBuf> {
        let idx_dir = data_dir.join("indexes");
        let Ok(rd) = fs::read_dir(&idx_dir) else {
            return Vec::new();
        };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let name = path.file_name()?.to_string_lossy();
                if !name.ends_with(".idx.lz4") {
                    return None;
                }
                let mtime = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .unwrap_or(std::time::UNIX_EPOCH);
                Some((mtime, path))
            })
            .collect();
        files.sort_by_key(|a| std::cmp::Reverse(a.0));
        files.into_iter().map(|(_, p)| p).collect()
    }

    /// Returns true if `target_dir` belongs to this volume's `drive_root` (case-insensitive).
    pub fn covers_path(&self, target_dir: &str) -> bool {
        let root_norm = self.drive_root.replace('/', "\\");
        let root_segs: Vec<String> = root_norm
            .split('\\')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase())
            .collect();
        if root_segs.is_empty() {
            return false;
        }
        let target_norm = target_dir.replace('/', "\\");
        let target_segs: Vec<String> = target_norm
            .split('\\')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase())
            .collect();
        target_segs.len() >= root_segs.len()
            && root_segs
                .iter()
                .zip(target_segs.iter())
                .all(|(r, t)| r == t)
    }

    /// Queries immediate child folders and files under `target_dir`, aggregating recursive
    /// allocated sizes and file counts for child folders, sorted by `size_bytes` descending.
    /// Returns `(total_children, limited_children)`.
    pub fn list_direct_children(
        &self,
        target_dir: &str,
        limit: usize,
    ) -> (usize, Vec<IndexChildEntry>) {
        let target_norm = target_dir.replace('/', "\\");
        let target_trimmed = target_norm.trim_end_matches('\\');
        let target_segs: Vec<String> = target_trimmed
            .split('\\')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase())
            .collect();
        if target_segs.is_empty() {
            return (0, Vec::new());
        }

        let mut buckets: HashMap<String, IndexChildEntry> = HashMap::new();

        for entry in self.entries.values() {
            if entry.in_recycle_bin {
                continue;
            }
            let entry_norm = entry.path.replace('/', "\\");
            let entry_segs: Vec<&str> = entry_norm.split('\\').filter(|s| !s.is_empty()).collect();
            if entry_segs.len() <= target_segs.len() {
                continue;
            }
            let matches_parent = target_segs
                .iter()
                .zip(entry_segs.iter())
                .all(|(t, e)| *t == e.to_lowercase());
            if !matches_parent {
                continue;
            }

            let child_name = entry_segs[target_segs.len()];
            let child_key = child_name.to_lowercase();
            let is_direct = entry_segs.len() == target_segs.len() + 1;

            let bucket = buckets.entry(child_key).or_insert_with(|| {
                let child_path = format!("{}\\{}", target_trimmed, child_name);
                IndexChildEntry {
                    name: child_name.to_string(),
                    path: child_path,
                    is_dir: !is_direct || entry.is_dir,
                    size_bytes: 0,
                    file_count: 0,
                    mtime: 0,
                }
            });

            if is_direct {
                bucket.name = child_name.to_string();
                bucket.path = entry.path.clone();
                if entry.is_dir {
                    bucket.is_dir = true;
                }
                if entry.mtime > bucket.mtime {
                    bucket.mtime = entry.mtime;
                }
                if !entry.is_dir {
                    bucket.size_bytes = bucket.size_bytes.saturating_add(entry.allocated_size);
                    bucket.file_count = bucket.file_count.saturating_add(1);
                }
            } else {
                bucket.is_dir = true;
                if entry.mtime > bucket.mtime {
                    bucket.mtime = entry.mtime;
                }
                if !entry.is_dir {
                    bucket.size_bytes = bucket.size_bytes.saturating_add(entry.allocated_size);
                    bucket.file_count = bucket.file_count.saturating_add(1);
                }
            }
        }

        let mut items: Vec<IndexChildEntry> = buckets.into_values().collect();
        items.sort_by(|a, b| {
            b.size_bytes
                .cmp(&a.size_bytes)
                .then_with(|| b.is_dir.cmp(&a.is_dir))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let total = items.len();
        items.truncate(limit);
        (total, items)
    }
}

/// Returns the process peak working set size in bytes via `K32GetProcessMemoryInfo`
/// (0 on non-Windows or if the query fails).
#[cfg(windows)]
pub fn process_peak_working_set_bytes() -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    let mut counters = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
        ..Default::default()
    };
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if ok != 0 {
        counters.peak_working_set_size as u64
    } else {
        0
    }
}

#[cfg(not(windows))]
pub fn process_peak_working_set_bytes() -> u64 {
    0
}

fn write_str(buf: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    buf.extend_from_slice(&(b.len() as u32).to_le_bytes());
    buf.extend_from_slice(b);
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .filter(|&end| end <= self.data.len())
            .ok_or_else(|| "unexpected EOF while decoding ATLAS index".to_string())?;
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_i64(&mut self) -> Result<i64, String> {
        let b = self.read_bytes(8)?;
        Ok(i64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_str(&mut self) -> Result<String, String> {
        let len = self.read_u32()? as usize;
        let b = self.read_bytes(len)?;
        String::from_utf8(b.to_vec()).map_err(|e| format!("invalid UTF-8 in ATLAS index: {}", e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mft::{FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT};

    fn synthetic_index() -> VolumeIndex {
        let mut entries = VolumeEntries::default();
        entries.insert(
            10,
            IndexedEntry {
                frn: 10,
                parent_frn: NTFS_ROOT_FRN,
                name: "Work".to_string(),
                path: r"C:\Work".to_string(),
                is_dir: true,
                attributes: 0x10,
                allocated_size: 0,
                mtime: 1000,
                ctime: 900,
                in_recycle_bin: false,
            },
        );
        entries.insert(
            20,
            IndexedEntry {
                frn: 20,
                parent_frn: 10,
                name: "a.bin".to_string(),
                path: r"C:\Work\a.bin".to_string(),
                is_dir: false,
                attributes: 0x20,
                allocated_size: 4096,
                mtime: 1001,
                ctime: 901,
                in_recycle_bin: false,
            },
        );
        VolumeIndex {
            version: INDEX_VERSION,
            volume_serial: 0x1234_ABCD,
            journal_id: 0x0000_0001_FEED_BEEF,
            last_usn: 5000,
            drive_root: "C:\\".to_string(),
            updated_at_unix: 1_700_000_000,
            entries,
        }
    }

    #[test]
    fn snapshot_mutation_copies_only_the_affected_shard() {
        let original = synthetic_index();
        let mut next = original.clone();
        let touched = VolumeEntries::shard(20);

        assert!(Arc::ptr_eq(&next.entries.shards, &original.entries.shards));
        next.entries.get_mut(&20).unwrap().allocated_size = 12;
        for (shard, (old, new)) in original
            .entries
            .shards
            .iter()
            .zip(next.entries.shards.iter())
            .enumerate()
        {
            assert_eq!(Arc::ptr_eq(old, new), shard != touched);
        }

        assert_eq!(original.entries[&20].allocated_size, 4096);
        assert_eq!(next.entries[&20].allocated_size, 12);
        assert_eq!(next.entries.remove(&20).unwrap().allocated_size, 12);
        assert_eq!(next.entries.len(), original.entries.len() - 1);
        assert_eq!(
            VolumeIndex::decode_binary(&next.encode_binary()).unwrap(),
            next
        );
    }

    #[test]
    fn lz4_binary_index_save_and_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!("atlas_idx_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let idx = synthetic_index();
        let saved_path = idx.save(&dir).expect("save index");
        assert!(saved_path.exists());
        assert!(saved_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains("vol_1234abcd_usn_00000001feedbeef.idx.lz4"));

        let loaded = VolumeIndex::load(&dir, 0x1234_ABCD, 0x0000_0001_FEED_BEEF)
            .expect("load index")
            .expect("index present");
        assert_eq!(loaded, idx);

        // Mismatched journal_id returns None (forces full rescan)
        let missing = VolumeIndex::load(&dir, 0x1234_ABCD, 0x9999).expect("load missing");
        assert!(missing.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_deltas_updates_entries_and_computes_folder_size_deltas() {
        let mut idx = synthetic_index();

        let deltas = vec![
            // New file created in C:\Work
            UsnDelta {
                frn: 21,
                file_id: 21,
                parent_frn: 10,
                name: "b.bin".to_string(),
                reason: 0x100,
                attributes: 0x20,
                usn: 5100,
                is_dir: false,
                is_deleted: false,
            },
            // Existing file a.bin grows from 4096 -> 10000
            UsnDelta {
                frn: 20,
                file_id: 20,
                parent_frn: 10,
                name: "a.bin".to_string(),
                reason: 0x2,
                attributes: 0x20,
                usn: 5200,
                is_dir: false,
                is_deleted: false,
            },
            // Cloud placeholder must be skipped without calling resolver
            UsnDelta {
                frn: 22,
                file_id: 22,
                parent_frn: 10,
                name: "cloud.bin".to_string(),
                reason: 0x100,
                attributes: FILE_ATTRIBUTE_RECALL_ON_OPEN,
                usn: 5250,
                is_dir: false,
                is_deleted: false,
            },
            // Reparse point must be skipped
            UsnDelta {
                frn: 23,
                file_id: 23,
                parent_frn: 10,
                name: "link_dir".to_string(),
                reason: 0x100,
                attributes: FILE_ATTRIBUTE_REPARSE_POINT | 0x10,
                usn: 5260,
                is_dir: true,
                is_deleted: false,
            },
        ];

        let summary = idx.apply_deltas(&deltas, 5300, |p, attrs| {
            assert!(
                !is_cloud_placeholder(attrs),
                "cloud placeholder must never be opened"
            );
            let s = p.to_string_lossy();
            if s.ends_with("b.bin") {
                Some((2048, 2000, 2000))
            } else if s.ends_with("a.bin") {
                Some((10000, 2001, 901))
            } else {
                None
            }
        });

        assert_eq!(summary.created, 1);
        assert_eq!(summary.updated, 1);
        assert_eq!(summary.skipped_cloud, 1);
        assert_eq!(summary.skipped_reparse, 1);
        assert_eq!(idx.last_usn, 5300);
        assert!(idx.entries.contains_key(&21));
        assert!(!idx.entries.contains_key(&22));
        assert!(!idx.entries.contains_key(&23));
        assert_eq!(idx.entries.get(&20).unwrap().allocated_size, 10000);
        assert_eq!(idx.entries.get(&21).unwrap().allocated_size, 2048);

        assert_eq!(summary.folder_deltas.len(), 1);
        let fd = &summary.folder_deltas[0];
        assert_eq!(fd.folder, r"C:\Work");
        // a.bin (+5904) + b.bin (+2048) = +7952
        assert_eq!(fd.delta_bytes, 7952);
        assert_eq!(fd.new_total_bytes, 12048);
        assert_eq!(fd.files_delta, 1);

        // Now delete b.bin
        let del = vec![UsnDelta {
            frn: 21,
            file_id: 21,
            parent_frn: 10,
            name: "b.bin".to_string(),
            reason: 0x200,
            attributes: 0x20,
            usn: 5400,
            is_dir: false,
            is_deleted: true,
        }];
        let summary2 = idx.apply_deltas(&del, 5400, |_, _| None);
        assert_eq!(summary2.deleted, 1);
        assert!(!idx.entries.contains_key(&21));
        assert_eq!(summary2.folder_deltas[0].delta_bytes, -2048);
        assert_eq!(summary2.folder_deltas[0].new_total_bytes, 10000);
        assert_eq!(summary2.folder_deltas[0].files_delta, -1);
    }

    #[test]
    fn versioned_checkpoint_detects_payload_corruption() {
        let mut index = synthetic_index();
        index.version = INDEX_VERSION;
        let mut bytes = index.encode_binary();
        assert_eq!(VolumeIndex::decode_binary(&bytes).unwrap(), index);
        bytes[30] ^= 1;
        assert!(VolumeIndex::decode_binary(&bytes).is_err());
    }

    #[test]
    fn decompress_index_bounded_rejects_oversized_and_corrupt_payloads() {
        // Too short (< 4 bytes)
        let err_short = decompress_index_bounded(&[1, 2], 1024).unwrap_err();
        assert!(err_short.contains("shorter than 4-byte"));

        // Crafted header claiming 1 GiB when cap is 1 MiB -> must fail before allocating
        let mut oversized = (1024u32 * 1024 * 1024).to_le_bytes().to_vec();
        oversized.extend_from_slice(&[0u8; 16]);
        let err_cap = decompress_index_bounded(&oversized, 1024 * 1024).unwrap_err();
        assert!(err_cap.contains("exceeds safety cap"));

        // Corrupt LZ4 body with small declared size -> clean error
        let mut corrupt = 64u32.to_le_bytes().to_vec();
        corrupt.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        let err_corrupt = decompress_index_bounded(&corrupt, 1024).unwrap_err();
        assert!(err_corrupt.contains("failed to decompress LZ4 index"));
    }
}

use super::AppState;
use crate::index::VolumeIndex;
use crate::index_children::DirectoryIndex;
use crate::search::{drive_key, SearchIndex, SearchRow};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) struct CachedVolumeIndex {
    pub volume: Arc<VolumeIndex>,
    listing: OnceLock<DirectoryIndex>,
    search: OnceLock<SearchIndex>,
}

impl CachedVolumeIndex {
    pub(super) fn new(volume: Arc<VolumeIndex>) -> Self {
        Self {
            volume,
            listing: OnceLock::new(),
            search: OnceLock::new(),
        }
    }

    pub(super) fn listing(&self) -> &DirectoryIndex {
        self.listing
            .get_or_init(|| DirectoryIndex::new(&self.volume))
    }

    pub(super) fn search(&self) -> &SearchIndex {
        self.search.get_or_init(|| {
            SearchIndex::new(
                self.volume
                    .entries
                    .values()
                    .filter(|row| !row.in_recycle_bin)
                    .map(|row| SearchRow {
                        id: format!("{:08x}:{:016x}", self.volume.volume_serial, row.frn),
                        name: row.name.clone(),
                        path: row.path.clone(),
                        is_dir: row.is_dir,
                        size_bytes: row.allocated_size,
                        mtime: row.mtime,
                    })
                    .collect(),
            )
        })
    }
}

type FileStamp = (PathBuf, SystemTime, u64);

#[derive(Default)]
pub(super) struct PersistedIndexCache {
    manifest: Vec<FileStamp>,
    files: HashMap<FileStamp, Arc<CachedVolumeIndex>>,
    volumes: BTreeMap<String, Arc<CachedVolumeIndex>>,
}

pub(super) fn load_persisted_volumes(state: &AppState) -> BTreeMap<String, Arc<CachedVolumeIndex>> {
    let files: Vec<_> = VolumeIndex::list_index_files(&state.data_dir)
        .into_iter()
        .filter_map(|file| {
            let meta = fs::metadata(&file).ok()?;
            Some((file, meta.modified().unwrap_or(UNIX_EPOCH), meta.len()))
        })
        .collect();

    let mut cache = state
        .index_cache
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    if cache.manifest != files {
        let mut volumes = BTreeMap::new();
        let mut used = HashSet::new();
        for stamp in &files {
            let existing = cache.files.get(stamp).cloned();
            let loaded = || {
                let volume = VolumeIndex::load_from_file(&stamp.0).ok()?;
                Some(Arc::new(CachedVolumeIndex::new(Arc::new(volume))))
            };
            if let Some(cached) = existing.or_else(loaded) {
                if let Some(root) = drive_key(&cached.volume.drive_root) {
                    let root = root.to_ascii_uppercase();
                    if let std::collections::btree_map::Entry::Vacant(entry) = volumes.entry(root) {
                        entry.insert(Arc::clone(&cached));
                        cache.files.insert(stamp.clone(), cached);
                        used.insert(stamp.clone());
                    }
                }
            }
        }
        cache.files.retain(|stamp, _| used.contains(stamp));
        cache.volumes = volumes;
        cache.manifest = files;
    }
    cache.volumes.clone()
}

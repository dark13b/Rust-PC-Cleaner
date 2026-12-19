use super::live_index::{PublishedChange, PublishedVolumes};
use super::AppState;
use crate::index::{IndexedEntry, VolumeIndex};
use crate::index_children::DirectoryIndex;
use crate::search::{drive_key, SearchIndex, SearchRow};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) struct CachedVolumeIndex {
    pub volume: Arc<VolumeIndex>,
    listing: OnceLock<DirectoryIndex>,
    search: OnceLock<VolumeSearch>,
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

    pub(super) fn search(&self) -> &VolumeSearch {
        self.search.get_or_init(|| {
            let base = SearchIndex::new(
                self.volume
                    .entries
                    .values()
                    .filter(|row| !row.in_recycle_bin)
                    .map(|row| search_row(self.volume.volume_serial, row))
                    .collect(),
            );
            VolumeSearch {
                count: base.len(),
                base: Arc::new(base),
                overlay: None,
                changed: HashSet::new(),
                hidden: HashSet::new(),
            }
        })
    }

    pub(super) fn overlay_entries(&self) -> usize {
        self.search.get().map_or(0, |s| s.changed.len())
    }

    fn advance_search(&self, previous: &Self, history: &VecDeque<PublishedChange>) {
        let Some(derived) = previous.search.get() else {
            return;
        };
        if previous.volume.volume_serial != self.volume.volume_serial
            || previous.volume.journal_id != self.volume.journal_id
            || previous.volume.last_usn >= self.volume.last_usn
        {
            return;
        }

        let mut cursor = previous.volume.last_usn;
        let mut touched = HashSet::new();
        for patch in history {
            if patch.to <= cursor {
                continue;
            }
            if patch.from != cursor || patch.to > self.volume.last_usn {
                return;
            }
            touched.extend(patch.frns.iter().copied());
            if touched.len() > MAX_SEARCH_OVERLAY {
                return;
            }
            cursor = patch.to;
        }
        if cursor != self.volume.last_usn {
            return;
        }

        let mut changed = derived.changed.clone();
        changed.extend(&touched);
        if changed.len() > MAX_SEARCH_OVERLAY {
            return;
        }

        let count_in = |volume: &VolumeIndex| {
            touched
                .iter()
                .filter(|id| visible_entry(volume, **id).is_some())
                .count()
        };
        let count = derived
            .count
            .saturating_sub(count_in(&previous.volume))
            .saturating_add(count_in(&self.volume));
        let serial = self.volume.volume_serial;
        let overlay = SearchIndex::new(
            changed
                .iter()
                .filter_map(|&id| visible_entry(&self.volume, id))
                .map(|row| search_row(serial, row))
                .collect(),
        );
        let hidden = changed.iter().map(|&id| search_id(serial, id)).collect();
        let _ = self.search.set(VolumeSearch {
            base: Arc::clone(&derived.base),
            count,
            overlay: Some(overlay),
            changed,
            hidden,
        });
    }
}

const MAX_SEARCH_OVERLAY: usize = 4096;

fn visible_entry(volume: &VolumeIndex, id: u64) -> Option<&IndexedEntry> {
    volume
        .entries
        .get(&id)
        .filter(|entry| !entry.in_recycle_bin)
}

fn search_id(serial: u32, frn: u64) -> String {
    format!("{serial:08x}:{frn:016x}")
}

fn search_row(serial: u32, row: &IndexedEntry) -> SearchRow {
    SearchRow {
        id: search_id(serial, row.frn),
        name: row.name.clone(),
        path: row.path.clone(),
        is_dir: row.is_dir,
        size_bytes: row.allocated_size,
        mtime: row.mtime,
    }
}

/// The overlay indexes only changed rows. A tombstone also hides any old row
/// with the same volume/file ID in the shared base index.
pub(super) struct VolumeSearch {
    base: Arc<SearchIndex>,
    overlay: Option<SearchIndex>,
    changed: HashSet<u64>,
    hidden: HashSet<String>,
    pub(super) count: usize,
}

impl VolumeSearch {
    pub(super) fn indexes(
        &self,
    ) -> impl Iterator<Item = (&SearchIndex, Option<&HashSet<String>>)> + '_ {
        let hidden = (!self.hidden.is_empty()).then_some(&self.hidden);
        std::iter::once((self.base.as_ref(), hidden))
            .chain(self.overlay.iter().map(|index| (index, None)))
    }
}

type FileStamp = (PathBuf, SystemTime, u64);

#[derive(Default)]
pub(super) struct PersistedIndexCache {
    manifest: Vec<FileStamp>,
    files: HashMap<FileStamp, Arc<CachedVolumeIndex>>,
    volumes: BTreeMap<String, Arc<CachedVolumeIndex>>,
    live_volumes: BTreeMap<String, Arc<CachedVolumeIndex>>,
}

pub(super) struct ReadVolumes {
    pub(super) volumes: BTreeMap<String, Arc<CachedVolumeIndex>>,
    pub(super) live: Arc<PublishedVolumes>,
}

pub(super) fn read_volumes(state: &AppState) -> ReadVolumes {
    let mut cache = state
        .index_cache
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let live = state.volume_snapshots.read();
    if live.coverage.is_empty() {
        refresh_persisted_volumes(state, &mut cache);
        return ReadVolumes {
            volumes: cache.volumes.clone(),
            live,
        };
    }

    // The live worker has established the current per-drive scope. Release the
    // persisted baseline rather than keeping duplicate full-volume indexes.
    cache.manifest.clear();
    cache.files.clear();
    cache.volumes.clear();
    let mut previous = std::mem::take(&mut cache.live_volumes);
    for (root, volume) in &live.volumes {
        let cached = match previous.remove(root) {
            Some(cached) if Arc::ptr_eq(&cached.volume, volume) => cached,
            older => {
                let cached = CachedVolumeIndex::new(Arc::clone(volume));
                if let Some((older, history)) = older.as_deref().zip(live.changes.get(root)) {
                    cached.advance_search(older, history);
                }
                Arc::new(cached)
            }
        };
        cache.live_volumes.insert(root.clone(), cached);
    }

    ReadVolumes {
        volumes: cache.live_volumes.clone(),
        live,
    }
}

pub(super) fn overlay_entries_by_volume(state: &AppState) -> BTreeMap<String, usize> {
    let cache = state
        .index_cache
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    cache
        .live_volumes
        .iter()
        .map(|(root, vol)| (root.clone(), vol.overlay_entries()))
        .collect()
}

fn refresh_persisted_volumes(state: &AppState, cache: &mut PersistedIndexCache) {
    let mut files: Vec<_> = VolumeIndex::list_index_files(&state.data_dir)
        .into_iter()
        .filter_map(|file| {
            let meta = fs::metadata(&file).ok()?;
            Some((file, meta.modified().unwrap_or(UNIX_EPOCH), meta.len()))
        })
        .collect();

    files.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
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
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::SearchQuery;

    fn sample_volume() -> VolumeIndex {
        let entry = |frn, name: &str| IndexedEntry {
            frn,
            parent_frn: 5,
            name: name.into(),
            path: format!("E:\\{name}"),
            is_dir: false,
            attributes: 0,
            allocated_size: 120,
            mtime: 100,
            ctime: 100,
            in_recycle_bin: false,
        };
        VolumeIndex {
            version: crate::index::INDEX_VERSION,
            volume_serial: 1,
            journal_id: 2,
            last_usn: 10,
            drive_root: "E:\\".into(),
            updated_at_unix: 100,
            entries: [
                (1, entry(1, "old-name")),
                (2, entry(2, "untouched")),
                (3, entry(3, "removed")),
                (4, entry(4, "recycled")),
            ]
            .into_iter()
            .collect(),
        }
    }

    #[test]
    fn search_overlay_keeps_base_postings_and_hides_modified_or_removed_rows() {
        let before = CachedVolumeIndex::new(Arc::new(sample_volume()));
        let old_search = before.search();
        let mut next = before.volume.as_ref().clone();
        let rename = next.entries.get_mut(&1).unwrap();
        rename.name = "new-name".into();
        rename.path = r"E:\moved\new-name".into();
        next.entries.remove(&3);
        next.entries.get_mut(&4).unwrap().in_recycle_bin = true;
        let mut inserted = next.entries[&1].clone();
        inserted.frn = 5;
        inserted.path = r"E:\another\new-name".into();
        next.entries.insert(inserted.frn, inserted);
        next.last_usn = 30;

        let after = CachedVolumeIndex::new(Arc::new(next));
        after.advance_search(
            &before,
            &[
                PublishedChange {
                    from: 10,
                    to: 20,
                    frns: Arc::from([1, 3]),
                },
                PublishedChange {
                    from: 20,
                    to: 30,
                    frns: Arc::from([4, 5]),
                },
            ]
            .into_iter()
            .collect(),
        );
        let derived = after.search();
        assert!(Arc::ptr_eq(&derived.base, &old_search.base));
        assert_eq!(derived.count, 3);

        let rebuilt = CachedVolumeIndex::new(Arc::clone(&after.volume));
        for text in [
            "",
            "old",
            "removed",
            "recycled",
            "new",
            "moved/new",
            "untouched",
        ] {
            let query = SearchQuery::parse(text, "").unwrap();
            for offset in 0..=3 {
                let incremental = SearchIndex::search_many(derived.indexes(), &query, offset, 1);
                let exact = SearchIndex::search_many(rebuilt.search().indexes(), &query, offset, 1);
                assert_eq!(incremental, exact, "{text}, offset {offset}");
            }
        }
        assert_eq!(
            old_search
                .base
                .search(&SearchQuery::parse("old", "").unwrap(), 0, 10)
                .items
                .len(),
            1,
        );

        let missed_patch = CachedVolumeIndex::new(Arc::clone(&after.volume));
        missed_patch.advance_search(
            &before,
            &[PublishedChange {
                from: 20,
                to: 30,
                frns: Arc::from([4, 5]),
            }]
            .into(),
        );
        assert!(missed_patch.search.get().is_none());
        assert!(!Arc::ptr_eq(&missed_patch.search().base, &old_search.base));
    }
}

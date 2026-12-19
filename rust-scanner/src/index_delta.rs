use crate::index::{FolderSizeDelta, IndexedEntry, VolumeIndex};
use crate::mft::{
    is_cloud_placeholder, is_recycle_bin_path, is_reparse_point, UsnDelta, FIRST_USER_FRN,
    NTFS_ROOT_FRN,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use windows_sys::Win32::System::Ioctl::{
    USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE, USN_REASON_HARD_LINK_CHANGE,
    USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ApplyGap {
    Cursor,
    Rename,
    Identity,
    Parent,
    Metadata,
    HardLink,
    TooLarge,
}

impl ApplyGap {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Cursor => "invalid_journal_cursor",
            Self::Rename => "incomplete_rename",
            Self::Identity => "record_identity_changed",
            Self::Parent => "unresolved_parent",
            Self::Metadata => "metadata_unavailable",
            Self::HardLink => "hard_link_changed",
            Self::TooLarge => "batch_limit_exceeded",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct JournalPatch {
    pub(crate) from: i64,
    pub(crate) to: i64,
    pub(crate) updated_at: u64,
    pub(crate) entries: HashMap<u64, Option<IndexedEntry>>,
}

impl JournalPatch {
    pub(crate) fn prepare(
        index: &VolumeIndex,
        deltas: &[UsnDelta],
        cursor: i64,
        resolve: impl Fn(&Path, &UsnDelta) -> Option<(u64, u64, u64)>,
        excluded: impl Fn(&str) -> bool,
    ) -> Result<Self, ApplyGap> {
        if cursor < index.last_usn
            || deltas
                .iter()
                .any(|d| d.usn < index.last_usn || d.usn >= cursor)
            || deltas.windows(2).any(|pair| pair[0].usn >= pair[1].usn)
        {
            return Err(ApplyGap::Cursor);
        }

        if deltas.len() > crate::mft::DEFAULT_MAX_USN_DELTAS {
            return Err(ApplyGap::TooLarge);
        }

        let mut pending_renames = HashSet::new();
        let mut renamed = HashSet::new();
        let mut replaced = HashSet::new();
        let mut latest: HashMap<u64, &UsnDelta> = HashMap::new();
        for d in deltas.iter().filter(|d| {
            d.frn >= FIRST_USER_FRN
                && (d.parent_frn >= FIRST_USER_FRN || d.parent_frn == NTFS_ROOT_FRN)
        }) {
            if d.reason & USN_REASON_HARD_LINK_CHANGE != 0 {
                return Err(ApplyGap::HardLink);
            }
            if let Some(previous) = latest.get(&d.frn) {
                if previous.file_id != d.file_id {
                    if previous.reason & USN_REASON_FILE_DELETE == 0
                        || d.reason & USN_REASON_FILE_CREATE == 0
                    {
                        return Err(ApplyGap::Identity);
                    }
                    replaced.insert(d.frn);
                } else if previous.reason & USN_REASON_FILE_DELETE != 0
                    && d.reason & USN_REASON_FILE_DELETE == 0
                {
                    continue;
                }
            }
            if d.reason & (USN_REASON_FILE_DELETE | USN_REASON_RENAME_NEW_NAME) != 0 {
                pending_renames.remove(&d.file_id);
                if d.reason & USN_REASON_RENAME_NEW_NAME != 0 {
                    renamed.insert(d.file_id);
                }
            } else if d.reason & USN_REASON_RENAME_OLD_NAME != 0 {
                pending_renames.insert(d.file_id);
                latest.insert(d.frn, d);
                continue;
            }

            // Other reasons can repeat the old name while the new name is pending.
            if !pending_renames.contains(&d.file_id) {
                latest.insert(d.frn, d);
            }
        }
        if !pending_renames.is_empty() {
            return Err(ApplyGap::Rename);
        }

        let mut entries = HashMap::with_capacity(latest.len());
        for (&frn, d) in &latest {
            let old = index.entries.get(&frn);
            let remove = d.reason & USN_REASON_FILE_DELETE != 0
                || is_reparse_point(d.attributes)
                || (!d.is_dir && is_cloud_placeholder(d.attributes));
            if remove {
                entries.insert(frn, None);
                continue;
            }
            if d.name.is_empty()
                || matches!(d.name.as_str(), "." | "..")
                || d.name.contains(['\\', '/', ':', '\0'])
            {
                return Err(ApplyGap::Parent);
            }
            if old.is_some_and(|old| {
                old.is_dir != d.is_dir || old.name != d.name || old.parent_frn != d.parent_frn
            }) && !renamed.contains(&d.file_id)
                && !replaced.contains(&frn)
            {
                return Err(ApplyGap::Identity);
            }
            entries.insert(
                frn,
                Some(IndexedEntry {
                    frn,
                    parent_frn: d.parent_frn,
                    name: d.name.clone(),
                    path: String::new(),
                    is_dir: d.is_dir,
                    attributes: d.attributes,
                    allocated_size: old.map_or(0, |e| e.allocated_size),
                    mtime: old.map_or(0, |e| e.mtime),
                    ctime: old.map_or(0, |e| e.ctime),
                    in_recycle_bin: false,
                }),
            );
        }

        let mut moved_folders: Vec<u64> = entries
            .iter()
            .filter_map(|(frn, new)| {
                let old = index.entries.get(frn)?;
                let moved = new
                    .as_ref()
                    .is_none_or(|new| new.name != old.name || new.parent_frn != old.parent_frn);
                (old.is_dir && moved).then_some(*frn)
            })
            .collect();
        if !moved_folders.is_empty() {
            let mut children: HashMap<u64, Vec<u64>> = HashMap::new();
            for old in index.entries.values() {
                let parent = match entries.get(&old.frn) {
                    Some(Some(new)) => new.parent_frn,
                    Some(None) => continue,
                    None => old.parent_frn,
                };
                children.entry(parent).or_default().push(old.frn);
            }
            let mut visited = HashSet::new();
            while let Some(folder) = moved_folders.pop() {
                if !visited.insert(folder) {
                    continue;
                }
                for child in children.get(&folder).into_iter().flatten() {
                    entries
                        .entry(*child)
                        .or_insert_with(|| index.entries.get(child).cloned());
                    if entries.len() > crate::mft::DEFAULT_MAX_USN_DELTAS {
                        return Err(ApplyGap::TooLarge);
                    }
                    if index.entries.get(child).is_some_and(|e| e.is_dir) {
                        moved_folders.push(*child);
                    }
                }
            }
        }

        let paths: HashMap<u64, String> = entries
            .iter()
            .filter_map(|(&frn, entry)| {
                entry
                    .as_ref()
                    .map(|_| resolve_path(index, &entries, frn).map(|path| (frn, path)))
            })
            .collect::<Result<_, _>>()?;
        for (frn, path) in paths {
            let Some(entry) = entries.get_mut(&frn).and_then(Option::as_mut) else {
                return Err(ApplyGap::Metadata);
            };
            let is_excluded = excluded(&path);
            if is_excluded && !entry.is_dir {
                entries.insert(frn, None);
                continue;
            }
            entry.in_recycle_bin = is_excluded || is_recycle_bin_path(&path.to_lowercase());
            entry.path = path;
            if let Some(delta) = latest.get(&frn) {
                if !is_excluded {
                    let (size, mtime, ctime) =
                        resolve(Path::new(&entry.path), delta).ok_or(ApplyGap::Metadata)?;
                    entry.allocated_size = size;
                    entry.mtime = mtime;
                    entry.ctime = ctime;
                }
            }
        }
        entries.retain(|frn, entry| index.entries.get(frn) != entry.as_ref());

        Ok(Self {
            from: index.last_usn,
            to: cursor,
            updated_at: crate::mft::unix_now_secs(),
            entries,
        })
    }

    pub(crate) fn apply(self, index: &mut VolumeIndex) -> Result<(), ApplyGap> {
        if self.from != index.last_usn
            || self.to < self.from
            || self
                .entries
                .iter()
                .any(|(frn, entry)| entry.as_ref().is_some_and(|e| e.frn != *frn))
        {
            return Err(ApplyGap::Cursor);
        }
        for (frn, entry) in self.entries {
            if let Some(entry) = entry {
                index.entries.insert(frn, entry);
            } else {
                index.entries.remove(&frn);
            }
        }
        index.last_usn = self.to;
        index.updated_at_unix = self.updated_at;
        Ok(())
    }

    pub(crate) fn folder_deltas(&self, index: &VolumeIndex) -> Vec<FolderSizeDelta> {
        if self.entries.is_empty() {
            return Vec::new();
        }
        DirectFolderTotals::from_index(index).apply(self, index, true)
    }
}

/// Allocated bytes in direct children, keyed by the parent FRN, independent of
/// its current path. The live worker keeps one table for its current checkpoint.
#[derive(Default)]
pub(crate) struct DirectFolderTotals(HashMap<u64, u128>);

#[derive(Default)]
struct ChangedFolder {
    bytes: i128,
    files: i64,
    parent_after: Option<u64>,
}

impl DirectFolderTotals {
    pub(crate) fn from_index(index: &VolumeIndex) -> Self {
        let mut totals = Self::default();
        for entry in index.entries.values().filter(|entry| counted_file(entry)) {
            if entry.allocated_size != 0 {
                *totals.0.entry(entry.parent_frn).or_default() += u128::from(entry.allocated_size);
            }
        }
        totals
    }

    pub(crate) fn apply(
        &mut self,
        patch: &JournalPatch,
        index: &VolumeIndex,
        notify: bool,
    ) -> Vec<FolderSizeDelta> {
        let mut changed: HashMap<&str, ChangedFolder> = HashMap::new();
        for (frn, new) in &patch.entries {
            let old = index.entries.get(frn).filter(|entry| counted_file(entry));
            let new = new.as_ref().filter(|entry| counted_file(entry));
            if !notify && old.map(file_allocation) == new.map(file_allocation) {
                continue;
            }
            for (entry, added) in [(old, false), (new, true)] {
                let Some(entry) = entry else {
                    continue;
                };
                self.adjust(entry, added);
                if !notify {
                    continue;
                }

                let Some((folder, _)) = entry.path.rsplit_once('\\') else {
                    continue;
                };
                let change = changed.entry(folder).or_default();
                let sign = if added { 1 } else { -1 };
                change.bytes += i128::from(sign) * i128::from(entry.allocated_size);
                change.files += sign;

                if added
                    || (change.parent_after.is_none()
                        && patch.entries.get(&entry.parent_frn).is_none_or(|parent| {
                            parent.as_ref().is_some_and(|parent| parent.path == folder)
                        }))
                {
                    change.parent_after = Some(entry.parent_frn);
                }
            }
        }

        if changed.is_empty() {
            return Vec::new();
        }
        let timestamp = chrono::Utc::now().to_rfc3339();
        changed
            .into_iter()
            .filter(|(_, change)| change.bytes != 0 || change.files != 0)
            .map(|(folder, change)| {
                let total = change
                    .parent_after
                    .and_then(|frn| self.0.get(&frn))
                    .copied()
                    .unwrap_or(0);
                FolderSizeDelta {
                    folder: if folder.ends_with(':') {
                        format!("{folder}\\")
                    } else {
                        folder.to_owned()
                    },
                    delta_bytes: change
                        .bytes
                        .clamp(i128::from(i64::MIN), i128::from(i64::MAX))
                        as i64,
                    files_delta: change.files,
                    new_total_bytes: u64::try_from(total).unwrap_or(u64::MAX),
                    timestamp: timestamp.clone(),
                }
            })
            .collect()
    }

    fn adjust(&mut self, entry: &IndexedEntry, added: bool) {
        if entry.allocated_size == 0 {
            return;
        }
        let bytes = u128::from(entry.allocated_size);
        if added {
            *self.0.entry(entry.parent_frn).or_default() += bytes;
        } else if let std::collections::hash_map::Entry::Occupied(mut total) =
            self.0.entry(entry.parent_frn)
        {
            *total.get_mut() = total.get().saturating_sub(bytes);
            if *total.get() == 0 {
                total.remove();
            }
        }
    }
}

fn counted_file(entry: &IndexedEntry) -> bool {
    !entry.is_dir && !entry.in_recycle_bin
}

fn file_allocation(entry: &IndexedEntry) -> (u64, u64) {
    (entry.parent_frn, entry.allocated_size)
}

fn resolve_path(
    index: &VolumeIndex,
    entries: &HashMap<u64, Option<IndexedEntry>>,
    frn: u64,
) -> Result<String, ApplyGap> {
    let mut path_parts = Vec::new();
    let mut seen = HashSet::new();
    let mut current = frn;
    let base = loop {
        if current == NTFS_ROOT_FRN {
            break index.drive_root.trim_end_matches('\\');
        }
        if !seen.insert(current) {
            return Err(ApplyGap::Parent);
        }
        let is_parent = current != frn;
        if let Some(candidate) = entries.get(&current) {
            let entry = candidate
                .as_ref()
                .filter(|e| !is_parent || e.is_dir)
                .ok_or(ApplyGap::Parent)?;
            path_parts.push(entry.name.as_str());
            current = entry.parent_frn;
        } else {
            let entry = index
                .entries
                .get(&current)
                .filter(|e| !is_parent || e.is_dir)
                .ok_or(ApplyGap::Parent)?;
            break entry.path.as_str();
        }
    };
    let mut path = base.to_owned();
    for part in path_parts.into_iter().rev() {
        path.push('\\');
        path.push_str(part);
    }
    Ok(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn baseline() -> VolumeIndex {
        let mut index = VolumeIndex {
            version: crate::index::INDEX_VERSION,
            volume_serial: 10,
            journal_id: 20,
            last_usn: 100,
            drive_root: r"Q:\".into(),
            updated_at_unix: 1,
            entries: crate::index::VolumeEntries::default(),
        };
        for (frn, parent_frn, name, path, is_dir, size) in [
            (16, 5, "work", r"Q:\work", true, 0),
            (17, 16, "nested", r"Q:\work\nested", true, 0),
            (18, 17, "file.txt", r"Q:\work\nested\file.txt", false, 32),
        ] {
            index.entries.insert(
                frn,
                IndexedEntry {
                    frn,
                    parent_frn,
                    name: name.into(),
                    path: path.into(),
                    is_dir,
                    attributes: 0,
                    allocated_size: size,
                    mtime: 1,
                    ctime: 1,
                    in_recycle_bin: false,
                },
            );
        }
        index
    }

    pub(crate) fn event(
        frn: u64,
        parent_frn: u64,
        name: &str,
        usn: i64,
        reason: u32,
        is_dir: bool,
    ) -> UsnDelta {
        UsnDelta {
            frn,
            file_id: (1 << 48) | frn,
            parent_frn,
            name: name.into(),
            usn,
            reason,
            attributes: 0,
            is_dir,
            is_deleted: reason & USN_REASON_FILE_DELETE != 0,
        }
    }

    fn prepare(index: &VolumeIndex, deltas: &[UsnDelta]) -> Result<JournalPatch, ApplyGap> {
        JournalPatch::prepare(
            index,
            deltas,
            200,
            |_, d| Some((if d.is_dir { 0 } else { 42 }, 1, 1)),
            |_| false,
        )
    }

    #[test]
    fn directory_move_repairs_all_paths_and_folder_delta_totals() {
        let baseline = baseline();
        let old = event(16, 5, "work", 110, USN_REASON_RENAME_OLD_NAME, true);
        let new = event(16, 5, "renamed", 120, USN_REASON_RENAME_NEW_NAME, true);
        let patch = prepare(&baseline, &[old, new]).unwrap();
        assert_eq!(patch.entries.len(), 3);
        let deltas = patch.folder_deltas(&baseline);
        assert!(deltas
            .iter()
            .any(|delta| delta.folder == r"Q:\work\nested" && delta.new_total_bytes == 0));
        assert!(deltas
            .iter()
            .any(|delta| delta.folder == r"Q:\renamed\nested" && delta.new_total_bytes == 32));
        let mut result = baseline.clone();
        patch.apply(&mut result).unwrap();
        assert_eq!(result.entries[&18].path, r"Q:\renamed\nested\file.txt");
        assert_eq!(result.last_usn, 200);
        assert_eq!(baseline.entries[&18].path, r"Q:\work\nested\file.txt");
    }

    #[test]
    fn direct_folder_totals_keep_untouched_children_and_track_silent_updates() {
        let mut index = baseline();
        let mut totals = DirectFolderTotals::from_index(&index);

        let create = event(21, 17, "second.txt", 110, USN_REASON_FILE_CREATE, false);
        let creation = prepare(&index, &[create]).unwrap();
        assert!(totals.apply(&creation, &index, false).is_empty());
        creation.apply(&mut index).unwrap();

        let resize = event(18, 17, "file.txt", 205, 0, false);
        let update =
            JournalPatch::prepare(&index, &[resize], 210, |_, _| Some((64, 1, 1)), |_| false)
                .unwrap();
        let changes = totals.apply(&update, &index, true);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].folder, r"Q:\work\nested");
        assert_eq!(changes[0].delta_bytes, 32);
        assert_eq!(changes[0].new_total_bytes, 42 + 64);
        assert_eq!(changes[0].files_delta, 0);
        update.apply(&mut index).unwrap();
    }

    #[test]
    fn incomplete_rename_or_identity_conflict_leaves_checkpoint_unchanged() {
        let baseline = baseline();
        let old = event(16, 5, "work", 110, USN_REASON_RENAME_OLD_NAME, true);
        assert_eq!(
            prepare(&baseline, std::slice::from_ref(&old)).unwrap_err(),
            ApplyGap::Rename
        );
        let mut new = event(16, 5, "renamed", 120, USN_REASON_RENAME_NEW_NAME, true);
        new.file_id ^= 1 << 48;
        assert_eq!(
            prepare(&baseline, &[old, new]).unwrap_err(),
            ApplyGap::Identity
        );
        assert_eq!(baseline.last_usn, 100);
    }

    #[test]
    fn missing_parent_and_metadata_are_gaps_and_do_not_commit_zeroes() {
        let baseline = baseline();
        let missing = event(21, 30, "new.txt", 120, USN_REASON_FILE_CREATE, false);
        assert_eq!(
            prepare(&baseline, &[missing]).unwrap_err(),
            ApplyGap::Parent
        );
        let changed = event(18, 17, "file.txt", 130, 0, false);
        let patch = JournalPatch::prepare(&baseline, &[changed], 200, |_, _| None, |_| false);
        assert_eq!(patch.unwrap_err(), ApplyGap::Metadata);
        assert_eq!(baseline.entries[&18].allocated_size, 32);
        assert_eq!(baseline.last_usn, 100);
    }

    #[test]
    fn deletes_and_cloud_placeholders_never_probe_metadata() {
        let mut index = baseline();
        let deleted = event(18, 17, "file.txt", 120, USN_REASON_FILE_DELETE, false);
        let mut skipped = event(19, 17, "cloud.txt", 130, USN_REASON_FILE_CREATE, false);
        skipped.attributes = crate::mft::FILE_ATTRIBUTE_OFFLINE;
        let patch = JournalPatch::prepare(
            &index,
            &[deleted, skipped],
            200,
            |_, _| panic!("unexpected metadata probe"),
            |_| false,
        )
        .unwrap();
        patch.apply(&mut index).unwrap();
        assert!(!index.entries.contains_key(&18));
        assert!(!index.entries.contains_key(&19));
    }

    #[test]
    fn move_burst_compaction_matches_fresh_rebuild_totals_and_hash() {
        let mut index = baseline();
        let mut expected_root_bytes = 0u64;
        // Build 40 subdirs × 8 files under Q:\work (320 files).
        let mut next_frn = 100u64;
        for d in 0..40u64 {
            let dir_frn = next_frn;
            next_frn += 1;
            index.entries.insert(
                dir_frn,
                IndexedEntry {
                    frn: dir_frn,
                    parent_frn: 16,
                    name: format!("sub_{d:02}"),
                    path: format!(r"Q:\work\sub_{d:02}"),
                    is_dir: true,
                    attributes: 0,
                    allocated_size: 0,
                    mtime: 1,
                    ctime: 1,
                    in_recycle_bin: false,
                },
            );
            for f in 0..8u64 {
                let file_frn = next_frn;
                next_frn += 1;
                let sz = (d + 1) * 100 + f * 7;
                expected_root_bytes += sz;
                index.entries.insert(
                    file_frn,
                    IndexedEntry {
                        frn: file_frn,
                        parent_frn: dir_frn,
                        name: format!("f_{f}.bin"),
                        path: format!(r"Q:\work\sub_{d:02}\f_{f}.bin"),
                        is_dir: false,
                        attributes: 0,
                        allocated_size: sz,
                        mtime: 1,
                        ctime: 1,
                        in_recycle_bin: false,
                    },
                );
            }
        }
        // Add destination parent Q:\archive
        index.entries.insert(
            50,
            IndexedEntry {
                frn: 50,
                parent_frn: 5,
                name: "archive".into(),
                path: r"Q:\archive".into(),
                is_dir: true,
                attributes: 0,
                allocated_size: 0,
                mtime: 1,
                ctime: 1,
                in_recycle_bin: false,
            },
        );

        let mut totals = DirectFolderTotals::from_index(&index);
        // Move Q:\work -> Q:\archive\work_moved, then rename back -> Q:\moved_final
        let patch1 = JournalPatch::prepare(
            &index,
            &[
                event(16, 5, "work", 110, USN_REASON_RENAME_OLD_NAME, true),
                event(16, 50, "work_moved", 120, USN_REASON_RENAME_NEW_NAME, true),
            ],
            150,
            |_, d| Some((if d.is_dir { 0 } else { 99 }, 2, 2)),
            |_| false,
        )
        .unwrap();
        let _ = totals.apply(&patch1, &index, true);
        patch1.apply(&mut index).unwrap();

        let patch2 = JournalPatch::prepare(
            &index,
            &[
                event(16, 50, "work_moved", 160, USN_REASON_RENAME_OLD_NAME, true),
                event(16, 5, "moved_final", 170, USN_REASON_RENAME_NEW_NAME, true),
            ],
            200,
            |_, d| Some((if d.is_dir { 0 } else { 99 }, 3, 3)),
            |_| false,
        )
        .unwrap();
        let _ = totals.apply(&patch2, &index, true);
        patch2.apply(&mut index).unwrap();

        // DirectFolderTotals must equal fresh rebuild.
        let fresh_totals = DirectFolderTotals::from_index(&index);
        assert_eq!(totals.0, fresh_totals.0);
        let moved_sum: u128 = index
            .entries
            .values()
            .filter(|e| !e.is_dir && e.path.starts_with(r"Q:\moved_final\sub_"))
            .map(|e| u128::from(e.allocated_size))
            .sum();
        assert_eq!(moved_sum, u128::from(expected_root_bytes));

        // Roundtrip save/load compaction produces identical content_hash.
        let tmp = std::env::temp_dir().join(format!(
            "atlas_move_burst_{}_{}",
            std::process::id(),
            index.last_usn
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let (_, written) = index.save_with_stats(&tmp).unwrap();
        assert!(written > 0);
        let reloaded = VolumeIndex::load(&tmp, index.volume_serial, index.journal_id)
            .unwrap()
            .unwrap();
        assert_eq!(reloaded.content_hash(), index.content_hash());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

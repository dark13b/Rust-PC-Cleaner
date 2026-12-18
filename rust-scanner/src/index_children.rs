use crate::index::{IndexChildEntry, VolumeIndex};
use std::collections::HashMap;

struct Child {
    entry: IndexChildEntry,
    explicit_path: bool,
}

/// Read-only directory listings derived once for a particular volume snapshot.
pub struct DirectoryIndex {
    children: HashMap<String, Vec<Child>>,
}

impl DirectoryIndex {
    pub fn new(volume: &VolumeIndex) -> Self {
        let mut children = HashMap::<String, HashMap<String, Child>>::new();
        children
            .entry(directory_key(&volume.drive_root))
            .or_default();
        for row in volume.entries.values().filter(|row| !row.in_recycle_bin) {
            let components: Vec<_> = row
                .path
                .split(['/', '\\'])
                .filter(|s| !s.is_empty())
                .collect();
            let Some(root) = components.first() else {
                continue;
            };
            let mut path = root.to_string();
            let mut key = root.to_lowercase();

            for (i, name) in components.iter().enumerate().skip(1) {
                path.push('\\');
                path.push_str(name);
                let name_key = name.to_lowercase();
                let direct = i + 1 == components.len();
                let bucket = children
                    .entry(key.clone())
                    .or_default()
                    .entry(name_key.clone())
                    .or_insert_with(|| Child {
                        entry: IndexChildEntry {
                            name: (*name).to_string(),
                            path: path.clone(),
                            is_dir: true,
                            size_bytes: 0,
                            file_count: 0,
                            mtime: 0,
                        },
                        explicit_path: false,
                    });
                if direct {
                    if !bucket.explicit_path || row.path < bucket.entry.path {
                        bucket.entry.name = (*name).to_string();
                        bucket.entry.path.clone_from(&row.path);
                    }
                    if !bucket.explicit_path && bucket.entry.file_count == 0 {
                        bucket.entry.is_dir = row.is_dir;
                    } else {
                        bucket.entry.is_dir |= row.is_dir;
                    }
                    bucket.explicit_path = true;
                } else {
                    bucket.entry.is_dir = true;
                    if !bucket.explicit_path && path < bucket.entry.path {
                        bucket.entry.name = (*name).to_string();
                        bucket.entry.path.clone_from(&path);
                    }
                }
                bucket.entry.mtime = bucket.entry.mtime.max(row.mtime);
                if !row.is_dir {
                    bucket.entry.size_bytes =
                        bucket.entry.size_bytes.saturating_add(row.allocated_size);
                    bucket.entry.file_count = bucket.entry.file_count.saturating_add(1);
                }
                key.push('\\');
                key.push_str(&name_key);
            }
            if row.is_dir {
                children.entry(key).or_default();
            }
        }

        Self {
            children: children
                .into_iter()
                .map(|(directory, buckets)| {
                    let mut items: Vec<_> = buckets.into_iter().collect();
                    items.sort_unstable_by(|(a_name, a), (b_name, b)| {
                        b.entry
                            .size_bytes
                            .cmp(&a.entry.size_bytes)
                            .then_with(|| b.entry.is_dir.cmp(&a.entry.is_dir))
                            .then_with(|| a_name.cmp(b_name))
                    });
                    (
                        directory,
                        items.into_iter().map(|(_, child)| child).collect(),
                    )
                })
                .collect(),
        }
    }

    /// Returns the child count and the requested prefix for a known directory.
    pub fn list_direct_children(
        &self,
        target: &str,
        limit: usize,
    ) -> Option<(usize, Vec<IndexChildEntry>)> {
        let children = self.children.get(&directory_key(target))?;
        let items = children
            .iter()
            .take(limit)
            .map(|child| {
                let mut entry = child.entry.clone();
                if !child.explicit_path {
                    let parent = target.replace('/', "\\");
                    entry.path = format!("{}\\{}", parent.trim_end_matches('\\'), entry.name);
                }
                entry
            })
            .collect();
        Some((children.len(), items))
    }
}

fn directory_key(path: &str) -> String {
    path.split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("\\")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexedEntry;

    #[test]
    fn directory_index_matches_linear_subtrees_on_synthetic_snapshot() {
        let mut volume = VolumeIndex {
            version: 1,
            volume_serial: 123,
            journal_id: 1,
            last_usn: 0,
            drive_root: "E:\\".into(),
            updated_at_unix: 0,
            entries: crate::index::VolumeEntries::default(),
        };
        for (frn, (path, is_dir, bytes, in_recycle_bin)) in [
            (r"E:\CAD", true, 0, false),
            (r"E:\CAD\Empty", true, 0, false),
            (r"E:\CAD\Large.rvt", false, 1000, false),
            (r"E:\CAD\Unindexed\deep\Small.txt", false, 2, false),
            (r"E:\CAD\Unindexed\deep\B.rvt", false, 1001, false),
            (r"E:\CAD\Light.txt", false, 1, false),
            (r"E:\CAD\recycled.txt", false, 2000, true),
            (r"E:\CAD2\Other.bin", false, 70, false),
        ]
        .into_iter()
        .enumerate()
        {
            let frn = frn as u64;
            volume.entries.insert(
                frn,
                IndexedEntry {
                    frn,
                    parent_frn: 0,
                    name: path.rsplit('\\').next().unwrap().into(),
                    path: path.into(),
                    is_dir,
                    attributes: 0,
                    allocated_size: bytes,
                    mtime: 100 + frn,
                    ctime: 0,
                    in_recycle_bin,
                },
            );
        }
        let listing = DirectoryIndex::new(&volume);
        for path in [
            r"E:\",
            "e:/cad/",
            r"E:\CAD\Unindexed",
            r"E:\CAD\Unindexed\deep",
            r"E:\CAD2",
            r"E:\CAD\Empty",
        ] {
            for limit in [0, 1, 2, 99] {
                assert_eq!(
                    listing.list_direct_children(path, limit),
                    Some(volume.list_direct_children(path, limit)),
                    "{path}"
                );
            }
        }
        assert!(listing.list_direct_children(r"E:\missing", 5).is_none());
    }
}

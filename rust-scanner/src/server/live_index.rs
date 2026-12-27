use super::{broadcast_folder_deltas, AppState};
use crate::index::VolumeIndex;
use crate::index_delta::{DirectFolderTotals, JournalPatch};
use crate::mft::{self, MftError, UsnJournalInfo};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};

const POLL: Duration = Duration::from_millis(50);
const RECOVERY_DELAY: Duration = Duration::from_secs(2);
const COMPACT_AFTER: usize = 128;
const STATE_DIR: &str = "live-index";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct VolumeCoverage {
    pub(crate) status: &'static str,
    pub(crate) reason: Option<String>,
    pub(crate) checkpoint_usn: Option<i64>,
    pub(crate) journal_next_usn: Option<i64>,
    pub(crate) last_updated_ms: Option<u64>,
    pub(crate) lag_bytes: Option<u64>,
    pub(crate) rebuilds: u64,
    pub(crate) batch_size: usize,
    pub(crate) publish_elapsed_ms: Option<u64>,
    pub(crate) last_change_to_publish_ms: Option<u64>,
    pub(crate) peak_working_set_bytes: Option<u64>,
    pub(crate) checkpoint_write_bytes: Option<u64>,
    pub(crate) overlay_entries: usize,
    pub(crate) cache_age_ms: Option<u64>,
    pub(crate) compaction_stall_ms: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) watched_roots: Vec<String>,
}

impl VolumeCoverage {
    fn new(status: &'static str, reason: &'static str) -> Self {
        Self {
            status,
            reason: Some(reason.to_owned()),
            checkpoint_usn: None,
            journal_next_usn: None,
            last_updated_ms: None,
            lag_bytes: None,
            rebuilds: 0,
            batch_size: 0,
            publish_elapsed_ms: None,
            last_change_to_publish_ms: None,
            peak_working_set_bytes: None,
            checkpoint_write_bytes: None,
            overlay_entries: 0,
            cache_age_ms: None,
            compaction_stall_ms: None,
            watched_roots: Vec::new(),
        }
    }

    fn gap(&mut self, status: &'static str, reason: &'static str) {
        self.status = status;
        self.reason = Some(reason.to_owned());
    }
}

#[derive(Clone)]
pub(crate) struct PublishedChange {
    pub(crate) from: i64,
    pub(crate) to: i64,
    pub(crate) frns: Arc<[u64]>,
}

#[derive(Clone, Default)]
pub(crate) struct PublishedVolumes {
    pub(crate) generation: u64,
    pub(crate) revision: u64,
    pub(crate) volumes: BTreeMap<String, Arc<VolumeIndex>>,
    pub(crate) coverage: BTreeMap<String, VolumeCoverage>,
    pub(crate) changes: BTreeMap<String, VecDeque<PublishedChange>>,
}

#[derive(Clone, Copy, Default, Serialize)]
pub(super) struct WorkerActivity {
    started_ms: u64,
    finished_ms: Option<u64>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct PublicationNotice {
    pub(super) resets: u64,
}

pub(crate) struct VolumeSnapshots {
    current: RwLock<Arc<PublishedVolumes>>,
    status: watch::Sender<PublicationNotice>,
    worker: Mutex<&'static str>,
    activity: Mutex<BTreeMap<String, WorkerActivity>>,
}

impl Default for VolumeSnapshots {
    fn default() -> Self {
        Self {
            current: RwLock::default(),
            status: watch::channel(PublicationNotice::default()).0,
            worker: Mutex::new("idle"),
            activity: Mutex::default(),
        }
    }
}

enum Publication {
    Keep,
    Replace(Arc<VolumeIndex>),
    Advance(Arc<VolumeIndex>, PublishedChange),
    Remove,
}

impl VolumeSnapshots {
    pub(crate) fn read(&self) -> Arc<PublishedVolumes> {
        self.current
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<PublicationNotice> {
        self.status.subscribe()
    }

    pub(super) fn worker_status(&self) -> &'static str {
        *self.worker.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn activity(&self) -> BTreeMap<String, WorkerActivity> {
        self.activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn started(&self, key: &str) {
        let mut activity = self.activity.lock().unwrap_or_else(|e| e.into_inner());
        activity.entry(key.to_owned()).or_default().started_ms = epoch_ms();
    }

    fn finished(&self, key: &str) {
        if let Some(activity) = self
            .activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(key)
        {
            activity.finished_ms = Some(epoch_ms());
        }
    }

    fn report_stalled(&self, drive: &str, activity: WorkerActivity) {
        let snapshot = self.read();
        let Some(coverage) = snapshot.coverage.get(drive) else {
            return;
        };
        let wait = if matches!(coverage.status, "building" | "repairing") {
            Duration::from_secs(120)
        } else {
            Duration::from_secs(30)
        };
        if activity
            .finished_ms
            .is_none_or(|done| done < activity.started_ms)
            && epoch_ms().saturating_sub(activity.started_ms) > wait.as_millis() as u64
        {
            let mut coverage = coverage.clone();
            let status = if snapshot.volumes.contains_key(drive) {
                "stale"
            } else {
                "failed"
            };
            coverage.gap(status, "worker_stalled");
            self.publish(drive, Publication::Keep, coverage);
        }
    }

    fn worker_status_set(&self, status: &'static str) {
        let mut current = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if *current != status {
            *current = status;
            self.status
                .send_modify(|notice| notice.resets = notice.resets.wrapping_add(1));
        }
    }

    fn publish(&self, drive: &str, index: Publication, coverage: VolumeCoverage) {
        let mut current = self.current.write().unwrap_or_else(|e| e.into_inner());
        let previous = current.coverage.get(drive);
        if matches!(index, Publication::Keep) && previous == Some(&coverage) {
            return;
        }
        let notify = previous
            .is_none_or(|old| old.status != coverage.status || old.reason != coverage.reason)
            || matches!(index, Publication::Replace(_) | Publication::Remove);
        let next = Arc::make_mut(&mut current);
        match index {
            Publication::Replace(index) => {
                next.generation = next.generation.wrapping_add(1);
                next.volumes.insert(drive.to_owned(), index);
                next.changes.remove(drive);
            }
            Publication::Advance(index, change) => {
                next.volumes.insert(drive.to_owned(), index);
                let changes = next.changes.entry(drive.to_owned()).or_default();
                changes.push_back(change);
                if changes.len() > COMPACT_AFTER {
                    changes.pop_front();
                }
            }
            Publication::Remove => {
                next.changes.remove(drive);
                if next.volumes.remove(drive).is_some() {
                    next.generation = next.generation.wrapping_add(1);
                }
            }
            Publication::Keep => {}
        }
        next.revision = next.revision.wrapping_add(1);
        next.coverage.insert(drive.to_owned(), coverage);
        self.status.send_modify(|notice| {
            if notify {
                notice.resets = notice.resets.wrapping_add(1);
            }
        });
    }
}

/// An atomic full checkpoint plus independently committed journal patches. Only
/// the live worker writes here. Foreground scans keep their existing index files.
#[derive(serde::Deserialize, Serialize)]
struct PatchEnvelope {
    checksum: String,
    payload: String,
}

struct CheckpointStore {
    root: PathBuf,
    excluded: String,
    _lock: fs::File,
}

impl CheckpointStore {
    fn open(data_dir: &Path) -> io::Result<Self> {
        let root = data_dir.join(STATE_DIR);
        fs::create_dir_all(root.join("indexes"))?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("writer.lock"))?;
        lock.try_lock()?;
        let canonical = fs::canonicalize(&root)?;
        let mut excluded = canonical
            .to_string_lossy()
            .replace('/', "\\")
            .to_lowercase();
        if let Some(stripped) = excluded.strip_prefix(r"\\?\") {
            excluded = stripped.to_owned();
        }
        Ok(Self {
            root,
            excluded,
            _lock: lock,
        })
    }

    fn excludes(&self, path: &str) -> bool {
        let path = path.to_lowercase();
        path == self.excluded
            || path
                .strip_prefix(&self.excluded)
                .is_some_and(|tail| tail.starts_with('\\'))
    }

    fn matching_patches(&self, index: &VolumeIndex) -> io::Result<BTreeMap<i64, PathBuf>> {
        let prefix = format!(
            "vol_{:08x}_usn_{:016x}_",
            index.volume_serial, index.journal_id
        );
        let mut files = BTreeMap::new();
        for file in fs::read_dir(self.root.join("indexes"))? {
            let file = file?;
            let name = file.file_name();
            let name = name.to_string_lossy();
            if let Some(number) = name
                .strip_prefix(&prefix)
                .and_then(|s| s.strip_suffix(".update"))
            {
                if let Ok(cursor) = number.parse::<i64>() {
                    files.insert(cursor, file.path());
                }
            }
        }
        Ok(files)
    }

    fn load(&self, serial: u32, journal_id: u64) -> Result<Option<(VolumeIndex, usize)>, ()> {
        let Some(mut index) = VolumeIndex::load(&self.root, serial, journal_id).map_err(|_| ())?
        else {
            return Ok(None);
        };
        if index.version != crate::index::INDEX_VERSION {
            return Err(());
        }
        let base = index.last_usn;
        let mut count = 0;
        for (from, path) in self.matching_patches(&index).map_err(|_| ())? {
            if from < base {
                continue; // A full checkpoint was committed before these patches were removed.
            }
            if from != index.last_usn {
                return Err(());
            }
            let len = fs::metadata(&path).map_err(|_| ())?.len();
            if len > crate::index::MAX_INDEX_DECOMPRESSED_BYTES as u64 {
                return Err(());
            }
            let envelope: PatchEnvelope =
                serde_json::from_reader(fs::File::open(path).map_err(|_| ())?).map_err(|_| ())?;
            if blake3::hash(envelope.payload.as_bytes()).to_hex().as_str() != envelope.checksum {
                return Err(());
            }
            let patch: JournalPatch = serde_json::from_str(&envelope.payload).map_err(|_| ())?;
            if patch.to <= from {
                return Err(());
            }
            patch.apply(&mut index).map_err(|_| ())?;
            count += 1;
        }
        Ok(Some((index, count)))
    }

    fn append(&self, index: &VolumeIndex, patch: &JournalPatch) -> Result<(), ()> {
        let path = self.root.join("indexes").join(format!(
            "vol_{:08x}_usn_{:016x}_{}.update",
            index.volume_serial, index.journal_id, patch.from,
        ));
        let payload = serde_json::to_string(patch).map_err(|_| ())?;
        // The serialized envelope can double the size because JSON escapes the payload again.
        if payload.len() > crate::index::MAX_INDEX_DECOMPRESSED_BYTES / 2 - 256 {
            return Err(());
        }
        let envelope = PatchEnvelope {
            checksum: blake3::hash(payload.as_bytes()).to_hex().to_string(),
            payload,
        };
        let value = serde_json::to_value(envelope).map_err(|_| ())?;
        crate::paths::atomic_write_json(&path, &value).map_err(|_| ())
    }

    fn compact(&self, index: &VolumeIndex) -> Result<u64, ()> {
        let files = self.matching_patches(index).map_err(|_| ())?;
        // A new base at USN N supersedes every transaction starting before N.
        let (_, written) = index.save_with_stats(&self.root).map_err(|_| ())?;
        for (from, path) in files {
            if let Err(error) = fs::remove_file(path) {
                if from >= index.last_usn && error.kind() != io::ErrorKind::NotFound {
                    return Err(());
                }
            }
        }
        Ok(written)
    }
}

struct VolumeWorker {
    folder_totals: DirectFolderTotals,
    index: Option<Arc<VolumeIndex>>,
    observed: Option<i64>,
    patches: usize,
    unknown_metadata: bool,
    coverage: VolumeCoverage,
    retry_at: Instant,
    rebuild: bool,
    retries: u8,
}

impl VolumeWorker {
    fn new() -> Self {
        Self {
            folder_totals: DirectFolderTotals::default(),
            index: None,
            observed: None,
            patches: 0,
            unknown_metadata: false,
            coverage: VolumeCoverage::new("building", "checking_journal"),
            retry_at: Instant::now(),
            rebuild: false,
            retries: 0,
        }
    }

    fn report(&self, state: &AppState, drive: &str, index: Publication) {
        state
            .volume_snapshots
            .publish(drive, index, self.coverage.clone());
    }

    fn fail(&mut self, state: &AppState, drive: &str, reason: &'static str, repair: bool) {
        let status = if self.index.is_some() {
            "stale"
        } else {
            "partial"
        };
        self.coverage.gap(status, reason);
        self.report(state, drive, Publication::Keep);
        self.rebuild |= repair;
        self.retry_at = Instant::now() + RECOVERY_DELAY;
    }

    fn mark_current(&mut self, checkpoint: i64, now: i64, batch: usize, start: Instant) {
        let elapsed_ms = start.elapsed().as_millis() as u64;
        self.coverage.status = if self.unknown_metadata {
            "partial"
        } else {
            "ready"
        };
        self.coverage.reason = self
            .unknown_metadata
            .then(|| "baseline_metadata_unavailable".to_owned());
        self.coverage.checkpoint_usn = Some(checkpoint);
        self.coverage.journal_next_usn = Some(now);
        self.coverage.lag_bytes = Some(0);
        self.coverage.batch_size = batch;
        let now_ms = epoch_ms();
        self.coverage.last_updated_ms = Some(now_ms);
        self.coverage.publish_elapsed_ms = Some(elapsed_ms);
        self.coverage.last_change_to_publish_ms = Some(elapsed_ms);
        self.coverage.peak_working_set_bytes = Some(crate::index::process_peak_working_set_bytes());
        self.coverage.cache_age_ms = self
            .index
            .as_ref()
            .map(|idx| now_ms.saturating_sub(idx.updated_at_unix.saturating_mul(1000)));
        self.retries = 0;
    }

    fn build(
        &mut self,
        state: &AppState,
        store: &CheckpointStore,
        drive: &str,
        journal: &UsnJournalInfo,
        start: Instant,
    ) -> Result<(), &'static str> {
        let status = if self.index.is_some() {
            "repairing"
        } else {
            "building"
        };
        let reason = self
            .coverage
            .reason
            .clone()
            .unwrap_or_else(|| "enumerating_volume".to_owned());
        self.coverage.status = status;
        self.coverage.reason = Some(reason);
        self.report(state, drive, Publication::Keep);
        self.coverage.rebuilds += 1;
        let scan = mft::enumerate_mft(drive).map_err(|err| journal_error(&err))?;
        let mut index = VolumeIndex::from_mft_scan(&scan);
        if index.journal_id != journal.journal_id {
            return Err("journal_gap");
        }
        index
            .entries
            .retain(|_, entry| entry.is_dir || !store.excludes(&entry.path));
        for entry in index.entries.values_mut() {
            entry.in_recycle_bin |= store.excludes(&entry.path);
        }
        let (deltas, cursor) = mft::read_usn_deltas(
            drive,
            index.journal_id,
            index.last_usn,
            mft::DEFAULT_MAX_USN_DELTAS,
        )
        .map_err(|err| journal_error(&err))?;
        let metadata = mft::JournalMetadata::open(drive).map_err(|err| journal_error(&err))?;
        let patch = JournalPatch::prepare(
            &index,
            &deltas,
            cursor,
            |_, delta| metadata.read(delta),
            |p| store.excludes(p),
        )
        .map_err(|gap| gap.reason())?;
        patch.apply(&mut index).map_err(|gap| gap.reason())?;
        let compact_start = Instant::now();
        let written = store
            .compact(&index)
            .map_err(|_| "checkpoint_write_failed")?;
        self.coverage.compaction_stall_ms = Some(compact_start.elapsed().as_millis() as u64);
        self.coverage.checkpoint_write_bytes = Some(written);
        self.unknown_metadata = incomplete_metadata(&index);
        self.folder_totals = DirectFolderTotals::from_index(&index);
        self.mark_current(cursor, cursor, deltas.len(), start);
        let index = Arc::new(index);
        self.index = Some(index.clone());
        self.observed = Some(cursor);
        self.patches = 0;
        self.rebuild = false;
        self.report(state, drive, Publication::Replace(index));
        Ok(())
    }

    fn tick(&mut self, state: &AppState, store: &CheckpointStore, drive: &str) {
        let start = Instant::now();
        if start < self.retry_at {
            return;
        }
        let volume = match mft::query_volume_info(drive) {
            Ok(volume) => volume,
            Err(err) => {
                self.fail(state, drive, journal_error(&err), false);
                return;
            }
        };
        if self
            .index
            .as_ref()
            .is_some_and(|index| index.volume_serial != volume.volume_serial)
        {
            *self = Self::new();
            self.report(state, drive, Publication::Remove);
        }
        let journal = match mft::query_usn_journal(drive) {
            Ok(journal) => journal,
            Err(err) => {
                self.fail(state, drive, journal_error(&err), false);
                return;
            }
        };
        if self.index.is_none() && !self.rebuild {
            match store.load(volume.volume_serial, journal.journal_id) {
                Ok(Some((index, count)))
                    if index
                        .drive_root
                        .trim_end_matches('\\')
                        .eq_ignore_ascii_case(drive) =>
                {
                    self.observed = Some(index.last_usn);
                    self.patches = count;
                    self.unknown_metadata = incomplete_metadata(&index);
                    self.folder_totals = DirectFolderTotals::from_index(&index);
                    self.coverage.gap("stale", "catching_up");
                    self.coverage.checkpoint_usn = Some(index.last_usn);
                    let index = Arc::new(index);
                    self.index = Some(index.clone());
                    self.report(state, drive, Publication::Replace(index));
                }
                Err(()) => {
                    self.coverage.gap("repairing", "checkpoint_corrupt");
                    self.report(state, drive, Publication::Keep);
                }
                _ => {}
            }
        }
        if self
            .index
            .as_ref()
            .is_some_and(|index| index.journal_id != journal.journal_id)
        {
            self.rebuild = true;
            self.coverage.gap("stale", "journal_gap");
            self.report(state, drive, Publication::Keep);
        }
        if self.rebuild || self.index.is_none() {
            if let Err(reason) = self.build(state, store, drive, &journal, start) {
                self.fail(state, drive, reason, true);
            }
            return;
        }

        let Some(index) = self.index.as_ref() else {
            return;
        };
        let observed = self.observed.unwrap_or(index.last_usn);
        self.coverage.journal_next_usn = Some(journal.next_usn);
        self.coverage.lag_bytes = Some(journal.next_usn.saturating_sub(observed).max(0) as u64);
        if observed == journal.next_usn && matches!(self.coverage.status, "ready" | "partial") {
            return;
        }
        let (deltas, cursor) = match mft::read_usn_deltas(
            drive,
            index.journal_id,
            observed,
            mft::DEFAULT_MAX_USN_DELTAS,
        ) {
            Ok(batch) => batch,
            Err(err) => {
                let rebuild = matches!(
                    err,
                    MftError::JournalChanged
                        | MftError::JournalMalformed
                        | MftError::DeltasTooLarge(_)
                );
                self.fail(state, drive, journal_error(&err), rebuild);
                return;
            }
        };
        let metadata = match mft::JournalMetadata::open(drive) {
            Ok(metadata) => metadata,
            Err(err) => {
                self.fail(state, drive, journal_error(&err), false);
                return;
            }
        };
        let patch = match JournalPatch::prepare(
            index,
            &deltas,
            cursor,
            |_, delta| metadata.read(delta),
            |p| store.excludes(p),
        ) {
            Ok(patch) => patch,
            Err(gap) => {
                self.retries = self.retries.saturating_add(1);
                let repair = gap == crate::index_delta::ApplyGap::TooLarge || self.retries >= 3;
                self.fail(state, drive, gap.reason(), repair);
                if !repair {
                    self.retry_at = Instant::now() + POLL * u32::from(self.retries);
                }
                return;
            }
        };

        let checkpoint = index.last_usn;
        self.coverage.batch_size = deltas.len();
        if patch.entries.is_empty() {
            self.observed = Some(cursor);
            // Writes for journal-only or local checkpoint activity need no disk
            // commit. The next real file change includes the skipped USN span.
            if !matches!(self.coverage.status, "ready" | "partial") {
                self.mark_current(checkpoint, cursor, deltas.len(), start);
                self.report(state, drive, Publication::Keep);
            }
            return;
        }
        self.commit_batch(state, store, drive, patch, deltas.len(), start);
    }

    fn commit_batch(
        &mut self,
        state: &AppState,
        store: &CheckpointStore,
        drive: &str,
        patch: JournalPatch,
        batch_size: usize,
        start: Instant,
    ) {
        let Some(index) = self.index.as_ref() else {
            return;
        };
        let cursor = patch.to;
        if store.append(index, &patch).is_err() {
            self.fail(state, drive, "checkpoint_write_failed", false);
            return;
        }
        let folder_deltas =
            self.folder_totals
                .apply(&patch, index, state.storage_delta_tx.receiver_count() > 0);
        let change = PublishedChange {
            from: patch.from,
            to: patch.to,
            frns: patch.entries.keys().copied().collect(),
        };
        let Some(index_arc) = self.index.as_mut() else {
            return;
        };
        let index = Arc::make_mut(index_arc);
        if patch.apply(index).is_err() {
            self.fail(state, drive, "checkpoint_corrupt", true);
            return;
        }
        self.observed = Some(cursor);
        self.patches += 1;
        let Some(index) = self.index.clone() else {
            return;
        };
        self.mark_current(cursor, cursor, batch_size, start);
        self.report(state, drive, Publication::Advance(index.clone(), change));
        broadcast_folder_deltas(&state.storage_delta_tx, folder_deltas);
        if self.patches >= COMPACT_AFTER {
            let compact_start = Instant::now();
            match store.compact(&index) {
                Ok(written) => {
                    self.patches = 0;
                    self.coverage.compaction_stall_ms =
                        Some(compact_start.elapsed().as_millis() as u64);
                    self.coverage.checkpoint_write_bytes = Some(written);
                    self.coverage.peak_working_set_bytes =
                        Some(crate::index::process_peak_working_set_bytes());
                }
                Err(()) => {
                    self.fail(state, drive, "checkpoint_compaction_failed", false);
                }
            }
        }
    }
}

fn incomplete_metadata(index: &VolumeIndex) -> bool {
    index
        .entries
        .values()
        .any(|e| !e.is_dir && e.mtime == 0 && e.ctime == 0 && e.allocated_size == 0)
}

fn epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

fn journal_error(err: &MftError) -> &'static str {
    match err {
        MftError::NotElevated => "elevation_required",
        MftError::NotNtfs(_) => "unsupported_filesystem",
        MftError::JournalNotActive => "journal_unavailable",
        MftError::JournalChanged => "journal_gap",
        MftError::JournalMalformed => "journal_invalid",
        MftError::DeltasTooLarge(_) => "batch_limit_exceeded",
        MftError::InvalidDrive(_) => "volume_unavailable",
        MftError::Io(_) => "journal_io_error",
    }
}

fn local_drives() -> Vec<String> {
    const DRIVE_FIXED: u32 = 3;
    let drives = unsafe { GetLogicalDrives() };
    (0..26)
        .filter_map(|bit| {
            if drives & (1 << bit) == 0 {
                return None;
            }
            let letter = b'A' + bit;
            let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
            (unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_FIXED)
                .then(|| format!("{}:\\", letter as char))
        })
        .collect()
}

pub fn spawn_usn_delta_producer(state: Arc<AppState>) -> Option<tokio::task::JoinHandle<()>> {
    if std::env::var("ATLAS_LIVE_INDEX").is_ok_and(|value| value == "0") {
        state.volume_snapshots.worker_status_set("disabled");
        return None;
    }
    if !mft::is_elevated() && mft::get_mft_helper_pipe().is_none() {
        if std::env::var("ATLAS_SCOPED_WATCH").is_ok_and(|value| value == "0") {
            state
                .volume_snapshots
                .worker_status_set("elevation_required");
            return None;
        }
        let roots = default_scoped_watch_roots();
        if roots.is_empty() {
            state
                .volume_snapshots
                .worker_status_set("elevation_required");
            return None;
        }
        state
            .volume_snapshots
            .worker_status_set("non_elevated_scoped_watch");
        return Some(tokio::spawn(run_scoped_watcher(state, roots)));
    }
    Some(tokio::spawn(async move {
        state.volume_snapshots.worker_status_set("starting");
        let data_dir = state.data_dir.clone();
        let store =
            match tokio::task::spawn_blocking(move || CheckpointStore::open(&data_dir)).await {
                Ok(Ok(store)) => Arc::new(store),
                _ => {
                    state
                        .volume_snapshots
                        .worker_status_set("checkpoint_unavailable");
                    return;
                }
            };
        let mut tasks =
            HashMap::<String, (tokio::task::JoinHandle<()>, watch::Sender<bool>)>::new();
        state.volume_snapshots.worker_status_set("running");
        let mut discovery = tokio::time::interval(RECOVERY_DELAY);
        loop {
            discovery.tick().await;
            let drives = match tokio::task::spawn_blocking(local_drives).await {
                Ok(drives) => drives,
                Err(_) => {
                    state.volume_snapshots.worker_status_set("discovery_failed");
                    continue;
                }
            };
            state.volume_snapshots.worker_status_set("running");
            let activity = state.volume_snapshots.activity();
            for (drive, (task, stop)) in &tasks {
                let key = drive.trim_end_matches('\\');
                if let Some(activity) = activity.get(key) {
                    state.volume_snapshots.report_stalled(key, *activity);
                }
                if !drives.contains(drive) {
                    stop.send_replace(true);
                }
                if task.is_finished() {
                    if drives.contains(drive) {
                        state.volume_snapshots.publish(
                            key,
                            Publication::Keep,
                            VolumeCoverage::new("failed", "worker_stopped"),
                        );
                    } else {
                        state.volume_snapshots.publish(
                            key,
                            Publication::Remove,
                            VolumeCoverage::new("partial", "volume_unavailable"),
                        );
                    }
                }
            }
            tasks.retain(|_, (task, _)| !task.is_finished());
            for drive in drives {
                tasks.entry(drive.clone()).or_insert_with(|| {
                    let (stop, stop_rx) = watch::channel(false);
                    let handle =
                        tokio::spawn(run_volume(state.clone(), store.clone(), drive, stop_rx));
                    (handle, stop)
                });
            }
        }
    }))
}

async fn run_volume(
    state: Arc<AppState>,
    store: Arc<CheckpointStore>,
    drive: String,
    stop: watch::Receiver<bool>,
) {
    let mut worker = VolumeWorker::new();
    let mut ticker = tokio::time::interval(POLL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let key = drive.trim_end_matches('\\').to_owned();
    loop {
        ticker.tick().await;
        if *stop.borrow() {
            state.volume_snapshots.publish(
                &key,
                Publication::Remove,
                VolumeCoverage::new("partial", "volume_unavailable"),
            );
            return;
        }
        let state = state.clone();
        let store = store.clone();
        let key = key.clone();
        let result = tokio::task::spawn_blocking(move || {
            if Instant::now() >= worker.retry_at {
                state.volume_snapshots.started(&key);
                worker.tick(&state, &store, &key);
                state.volume_snapshots.finished(&key);
                // A slow I/O call can recover without returning changed entries.
                let stalled = state
                    .volume_snapshots
                    .read()
                    .coverage
                    .get(&key)
                    .is_some_and(|c| c.reason.as_deref() == Some("worker_stalled"));
                if stalled {
                    worker.report(&state, &key, Publication::Keep);
                }
            }
            worker
        })
        .await;
        match result {
            Ok(next) => worker = next,
            Err(_) => return, // The supervisor reports the failure and restarts this worker.
        }
    }
}

#[cfg(test)]
impl VolumeSnapshots {
    pub(super) fn publish_search_fixture(
        &self,
        drive: &str,
        index: Arc<VolumeIndex>,
        change: Option<PublishedChange>,
    ) {
        let publication = match change {
            Some(change) => Publication::Advance(index, change),
            None => Publication::Replace(index),
        };
        self.publish(
            drive,
            publication,
            VolumeCoverage::new("ready", "synthetic"),
        );
    }
}

// ============================================================================
// #75: Non-Elevated Scoped Directory Watcher (ReadDirectoryChangesW)
// ============================================================================

const SCOPED_DEFAULT_MAX_ENTRIES: usize = 50_000;
const SCOPED_MAX_DEPTH: usize = 16;

fn synthetic_frn(path_lower: &str) -> u64 {
    let hash = blake3::hash(path_lower.as_bytes());
    let b = hash.as_bytes();
    let raw = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
    raw.max(crate::mft::FIRST_USER_FRN)
}

fn scoped_cache_path(data_dir: &Path, drive_key: &str) -> PathBuf {
    let tag = blake3::hash(drive_key.to_ascii_lowercase().as_bytes()).to_hex();
    data_dir
        .join(STATE_DIR)
        .join(format!("scoped_{}.idx.lz4", &tag[..12]))
}

fn scoped_volume_serial(drive_key: &str) -> u32 {
    let hash = blake3::hash(format!("scoped:{drive_key}").as_bytes());
    let b = hash.as_bytes();
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

pub(crate) fn default_scoped_watch_roots() -> Vec<PathBuf> {
    if let Ok(raw) = std::env::var("ATLAS_SCOPED_WATCH_ROOTS") {
        let roots: Vec<PathBuf> = raw
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .collect();
        if !roots.is_empty() {
            return roots;
        }
    }
    let mut roots = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let base = PathBuf::from(profile);
        for sub in ["Desktop", "Documents", "Downloads"] {
            let p = base.join(sub);
            if p.is_dir() {
                roots.push(p);
            }
        }
    }
    roots
}

fn walk_scoped_root(root: &Path, max_entries: usize, entries: &mut crate::index::VolumeEntries) {
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut count = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if count >= max_entries || depth > SCOPED_MAX_DEPTH {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for item in rd.flatten() {
            if count >= max_entries {
                break;
            }
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            #[cfg(windows)]
            let attrs = {
                use std::os::windows::fs::MetadataExt;
                meta.file_attributes()
            };
            #[cfg(not(windows))]
            let attrs = 0u32;
            if mft::is_reparse_point(attrs) || (!meta.is_dir() && mft::is_cloud_placeholder(attrs))
            {
                continue;
            }
            let Some(entry) = scoped_entry_from_meta(&path, &meta, attrs) else {
                continue;
            };
            let is_dir = entry.is_dir;
            entries.insert(entry.frn, entry);
            count += 1;
            if is_dir && depth < SCOPED_MAX_DEPTH {
                stack.push((path, depth + 1));
            }
        }
    }
}

fn scoped_entry_from_meta(
    path: &Path,
    meta: &fs::Metadata,
    attrs: u32,
) -> Option<crate::index::IndexedEntry> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let path_str = path.to_string_lossy().replace('/', "\\");
    let path_lower = path_str.to_lowercase();
    let parent_lower = path
        .parent()
        .map(|p| p.to_string_lossy().replace('/', "\\").to_lowercase())
        .unwrap_or_default();
    let frn = synthetic_frn(&path_lower);
    let parent_frn = if parent_lower.is_empty() {
        crate::mft::NTFS_ROOT_FRN
    } else {
        synthetic_frn(&parent_lower)
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let ctime = meta
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let is_dir = meta.is_dir();
    Some(crate::index::IndexedEntry {
        frn,
        parent_frn,
        name,
        path: path_str,
        is_dir,
        attributes: attrs,
        allocated_size: if is_dir { 0 } else { meta.len() },
        mtime,
        ctime,
        in_recycle_bin: mft::is_recycle_bin_path(&path_lower),
    })
}

pub(crate) struct ScopedWatcher {
    data_dir: PathBuf,
    roots: Vec<PathBuf>,
    max_entries_per_root: usize,
    pub(crate) volumes: BTreeMap<String, VolumeIndex>,
    last_change_to_publish_ms: BTreeMap<String, u64>,
    last_updated_ms: BTreeMap<String, u64>,
}

impl ScopedWatcher {
    pub(crate) fn build_initial(
        data_dir: &Path,
        roots: &[PathBuf],
        max_entries_per_root: usize,
    ) -> Result<Self, String> {
        let mut by_drive: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for root in roots {
            if !root.is_dir() {
                continue;
            }
            if let Some(drive) = crate::search::drive_key(&root.to_string_lossy()) {
                by_drive
                    .entry(drive.to_ascii_uppercase())
                    .or_default()
                    .push(root.clone());
            }
        }
        let mut volumes = BTreeMap::new();
        let mut last_change_to_publish_ms = BTreeMap::new();
        let mut last_updated_ms = BTreeMap::new();
        let now_ms = epoch_ms();

        for (drive, drive_roots) in by_drive {
            let start = Instant::now();
            let cache_path = scoped_cache_path(data_dir, &drive);
            let serial = scoped_volume_serial(&drive);
            let loaded = if cache_path.exists() {
                VolumeIndex::load_from_file(&cache_path)
                    .ok()
                    .filter(|idx| idx.volume_serial == serial && idx.journal_id == 0)
            } else {
                None
            };
            let idx = match loaded {
                Some(idx) => idx,
                None => {
                    let mut entries = crate::index::VolumeEntries::default();
                    for root in &drive_roots {
                        walk_scoped_root(root, max_entries_per_root, &mut entries);
                    }
                    let idx = VolumeIndex {
                        version: crate::index::INDEX_VERSION,
                        volume_serial: serial,
                        journal_id: 0,
                        last_usn: 1,
                        drive_root: format!("{drive}\\"),
                        updated_at_unix: now_ms / 1000,
                        entries,
                    };
                    let _ = idx.save_to_path_with_stats(&cache_path);
                    idx
                }
            };
            last_change_to_publish_ms.insert(drive.clone(), start.elapsed().as_millis() as u64);
            last_updated_ms.insert(drive.clone(), now_ms);
            volumes.insert(drive, idx);
        }

        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            roots: roots.to_vec(),
            max_entries_per_root,
            volumes,
            last_change_to_publish_ms,
            last_updated_ms,
        })
    }

    #[cfg(test)]
    pub(crate) fn apply_event(
        &mut self,
        action: u32,
        path: &Path,
        started: Instant,
    ) -> Option<u64> {
        self.apply_event_detailed(action, path, started)
            .and_then(|(_, frns)| frns.into_iter().next())
    }

    /// Applies a single scoped watcher event, handling directory subtree removal/rename (A36)
    /// and returning `(drive, affected_frns)` for incremental publication (B12).
    pub(crate) fn apply_event_detailed(
        &mut self,
        action: u32,
        path: &Path,
        started: Instant,
    ) -> Option<(String, Vec<u64>)> {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED,
            FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME,
        };
        let path_str = path.to_string_lossy().replace('/', "\\");
        let drive = crate::search::drive_key(&path_str)?.to_ascii_uppercase();
        let volume = self.volumes.get_mut(&drive)?;
        let path_lower = path_str.trim_end_matches('\\').to_lowercase();
        let frn = synthetic_frn(&path_lower);
        let mut affected_frns: Vec<u64> = Vec::new();

        match action {
            FILE_ACTION_REMOVED | FILE_ACTION_RENAMED_OLD_NAME => {
                let removed = volume.entries.remove(&frn);
                let was_dir = removed.as_ref().is_some_and(|e| e.is_dir);
                if removed.is_some() {
                    affected_frns.push(frn);
                }
                // A36 & B12: Only scan for descendants when the removed target was a known directory,
                // never on single-file or unindexed removals.
                if was_dir {
                    let prefix = format!("{path_lower}\\");
                    let descendant_frns: Vec<u64> = volume
                        .entries
                        .iter()
                        .filter_map(|(&k, e)| {
                            if e.path.to_lowercase().starts_with(&prefix) {
                                Some(k)
                            } else {
                                None
                            }
                        })
                        .collect();
                    for df in descendant_frns {
                        if volume.entries.remove(&df).is_some() {
                            affected_frns.push(df);
                        }
                    }
                }
            }
            FILE_ACTION_ADDED | FILE_ACTION_MODIFIED | FILE_ACTION_RENAMED_NEW_NAME => {
                let Ok(meta) = fs::symlink_metadata(path) else {
                    return None;
                };
                #[cfg(windows)]
                let attrs = {
                    use std::os::windows::fs::MetadataExt;
                    meta.file_attributes()
                };
                #[cfg(not(windows))]
                let attrs = 0u32;
                if mft::is_reparse_point(attrs)
                    || (!meta.is_dir() && mft::is_cloud_placeholder(attrs))
                {
                    if volume.entries.remove(&frn).is_some() {
                        affected_frns.push(frn);
                    }
                } else if let Some(entry) = scoped_entry_from_meta(path, &meta, attrs) {
                    // B12: Skip no-op modification events when metadata is unchanged.
                    if action == FILE_ACTION_MODIFIED {
                        if let Some(prev) = volume.entries.get(&frn) {
                            if prev.is_dir == entry.is_dir
                                && prev.attributes == entry.attributes
                                && prev.allocated_size == entry.allocated_size
                                && prev.mtime == entry.mtime
                            {
                                return None;
                            }
                        }
                    }
                    let is_dir = entry.is_dir;
                    volume.entries.insert(frn, entry);
                    affected_frns.push(frn);
                    // A36: When a directory is added or renamed into place, index its subtree.
                    if is_dir && matches!(action, FILE_ACTION_ADDED | FILE_ACTION_RENAMED_NEW_NAME)
                    {
                        let mut sub_entries = crate::index::VolumeEntries::default();
                        walk_scoped_root(
                            path,
                            self.max_entries_per_root.min(4_096),
                            &mut sub_entries,
                        );
                        for (&sfrn, sentry) in sub_entries.iter() {
                            volume.entries.insert(sfrn, sentry.clone());
                            if sfrn != frn {
                                affected_frns.push(sfrn);
                            }
                        }
                    }
                }
            }
            _ => {}
        }

        if !affected_frns.is_empty() {
            volume.last_usn = volume.last_usn.saturating_add(1);
            let now_ms = epoch_ms();
            volume.updated_at_unix = now_ms / 1000;
            self.last_updated_ms.insert(drive.clone(), now_ms);
            self.last_change_to_publish_ms
                .insert(drive.clone(), started.elapsed().as_millis() as u64);
            Some((drive, affected_frns))
        } else {
            None
        }
    }

    pub(crate) fn reconcile_root(&mut self, root: &Path, started: Instant) {
        let root_str = root.to_string_lossy().replace('/', "\\");
        let Some(drive) = crate::search::drive_key(&root_str).map(|d| d.to_ascii_uppercase())
        else {
            return;
        };
        let Some(volume) = self.volumes.get_mut(&drive) else {
            return;
        };
        let root_lower = root_str.trim_end_matches('\\').to_lowercase();
        volume.entries.retain(|_, e| {
            let p = e.path.to_lowercase();
            !(p == root_lower
                || p.strip_prefix(&root_lower)
                    .is_some_and(|tail| tail.starts_with('\\')))
        });
        walk_scoped_root(root, self.max_entries_per_root, &mut volume.entries);
        volume.last_usn = volume.last_usn.saturating_add(1);
        let now_ms = epoch_ms();
        volume.updated_at_unix = now_ms / 1000;
        self.last_updated_ms.insert(drive.clone(), now_ms);
        self.last_change_to_publish_ms
            .insert(drive.clone(), started.elapsed().as_millis() as u64);
        let _ = volume.save_to_path_with_stats(&scoped_cache_path(&self.data_dir, &drive));
    }

    pub(crate) fn save_all(&self) -> Result<(), String> {
        for (drive, volume) in &self.volumes {
            volume.save_to_path_with_stats(&scoped_cache_path(&self.data_dir, drive))?;
        }
        Ok(())
    }

    fn build_coverage(&self, drive: &str) -> VolumeCoverage {
        let watched_roots: Vec<String> = self
            .roots
            .iter()
            .filter(|r| {
                crate::search::drive_key(&r.to_string_lossy())
                    .is_some_and(|d| d.eq_ignore_ascii_case(drive))
            })
            .map(|r| r.to_string_lossy().into_owned())
            .collect();
        let mut coverage = VolumeCoverage::new("partial", "non_elevated_scoped_watch");
        coverage.watched_roots = watched_roots;
        coverage.last_updated_ms = self.last_updated_ms.get(drive).copied();
        coverage.last_change_to_publish_ms = self.last_change_to_publish_ms.get(drive).copied();
        coverage.peak_working_set_bytes = Some(crate::index::process_peak_working_set_bytes());
        coverage
    }

    pub(crate) fn publish_to(&self, snapshots: &VolumeSnapshots) {
        for (drive, volume) in &self.volumes {
            let coverage = self.build_coverage(drive);
            snapshots.publish(
                drive,
                Publication::Replace(Arc::new(volume.clone())),
                coverage,
            );
        }
    }

    /// Publishes only a single drive incrementally (`Publication::Advance`) when `frns` are
    /// provided, or replaces only that drive when `frns` is `None` (B12).
    pub(crate) fn publish_drive_incremental(
        &self,
        snapshots: &VolumeSnapshots,
        drive: &str,
        from_usn: i64,
        frns: Option<Vec<u64>>,
    ) {
        let Some(volume) = self.volumes.get(drive) else {
            return;
        };
        let mut coverage = self.build_coverage(drive);
        let pub_kind = match frns {
            Some(mut changed) if !changed.is_empty() => {
                changed.sort_unstable();
                changed.dedup();
                coverage.batch_size = changed.len();
                Publication::Advance(
                    Arc::new(volume.clone()),
                    PublishedChange {
                        from: from_usn,
                        to: volume.last_usn,
                        frns: Arc::from(changed),
                    },
                )
            }
            Some(_) => return,
            None => Publication::Replace(Arc::new(volume.clone())),
        };
        snapshots.publish(drive, pub_kind, coverage);
    }
}

async fn run_scoped_watcher(state: Arc<AppState>, roots: Vec<PathBuf>) {
    let data_dir = state.data_dir.clone();
    let initial_roots = roots.clone();
    let watcher = match tokio::task::spawn_blocking(move || {
        ScopedWatcher::build_initial(&data_dir, &initial_roots, SCOPED_DEFAULT_MAX_ENTRIES)
    })
    .await
    {
        Ok(Ok(w)) => w,
        _ => {
            state
                .volume_snapshots
                .worker_status_set("scoped_watch_failed");
            return;
        }
    };
    watcher.publish_to(&state.volume_snapshots);
    let watcher = Arc::new(Mutex::new(watcher));

    #[cfg(windows)]
    {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(PathBuf, Option<(u32, PathBuf)>)>(256);
        for root in roots {
            let tx = tx.clone();
            std::thread::spawn(move || watch_root_win32(root, tx));
        }
        drop(tx);

        let mut last_persist = Instant::now();
        while let Some(first) = rx.recv().await {
            // B12: Batch bursty filesystem events over a short 75 ms window before publishing
            // incrementally per changed drive instead of full-index Replace per event.
            let mut batch = vec![first];
            tokio::time::sleep(Duration::from_millis(75)).await;
            while batch.len() < 512 {
                match rx.try_recv() {
                    Ok(ev) => batch.push(ev),
                    Err(_) => break,
                }
            }
            let started = Instant::now();
            let w = Arc::clone(&watcher);
            let st = Arc::clone(&state);
            let persist_now = last_persist.elapsed() >= Duration::from_secs(30);
            if persist_now {
                last_persist = Instant::now();
            }
            let _ = tokio::task::spawn_blocking(move || {
                let mut guard = w.lock().unwrap_or_else(|e| e.into_inner());
                let prev_usns: BTreeMap<String, i64> = guard
                    .volumes
                    .iter()
                    .map(|(d, v)| (d.clone(), v.last_usn))
                    .collect();
                let mut changed_by_drive: BTreeMap<String, Option<Vec<u64>>> = BTreeMap::new();

                for (root, event) in batch {
                    match event {
                        None => {
                            guard.reconcile_root(&root, started);
                            if let Some(d) = crate::search::drive_key(&root.to_string_lossy()) {
                                changed_by_drive.insert(d.to_ascii_uppercase(), None);
                            }
                        }
                        Some((action, path)) => {
                            if let Some((drive, frns)) =
                                guard.apply_event_detailed(action, &path, started)
                            {
                                match changed_by_drive.get_mut(&drive) {
                                    Some(None) => {} // already scheduled for full drive Replace
                                    Some(Some(vec)) => vec.extend(frns),
                                    None => {
                                        changed_by_drive.insert(drive, Some(frns));
                                    }
                                }
                            }
                        }
                    }
                }

                for (drive, frns_opt) in changed_by_drive {
                    let from_usn = prev_usns.get(&drive).copied().unwrap_or(0);
                    guard.publish_drive_incremental(
                        &st.volume_snapshots,
                        &drive,
                        from_usn,
                        frns_opt,
                    );
                }
                if persist_now {
                    let _ = guard.save_all();
                }
            })
            .await;
        }
    }
    #[cfg(not(windows))]
    {
        let _ = watcher;
    }
}

#[cfg(windows)]
fn watch_root_win32(
    root: PathBuf,
    tx: tokio::sync::mpsc::Sender<(PathBuf, Option<(u32, PathBuf)>)>,
) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_NOTIFY_ENUM_DIR, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY,
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    let wide: Vec<u16> = OsStr::new(&root)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return;
    }

    let mut buffer = vec![0u32; 16 * 1024]; // 64 KiB aligned buffer
    let notify_filter = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE;

    loop {
        let mut bytes_returned = 0u32;
        let ok = unsafe {
            ReadDirectoryChangesW(
                handle,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * std::mem::size_of::<u32>()) as u32,
                1, // recursive subtree watch
                notify_filter,
                &mut bytes_returned,
                std::ptr::null_mut(),
                None,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NOTIFY_ENUM_DIR {
                if tx.blocking_send((root.clone(), None)).is_err() {
                    break;
                }
                continue;
            }
            break;
        }
        if bytes_returned == 0 {
            // Buffer overflow reported via zero-byte return -> reconcile root.
            if tx.blocking_send((root.clone(), None)).is_err() {
                break;
            }
            continue;
        }

        let byte_slice = unsafe {
            std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), bytes_returned as usize)
        };
        let mut offset = 0usize;
        while offset.is_multiple_of(4)
            && offset
                .checked_add(std::mem::size_of::<FILE_NOTIFY_INFORMATION>())
                .is_some_and(|end| end <= byte_slice.len())
        {
            let info =
                unsafe { &*(byte_slice.as_ptr().add(offset) as *const FILE_NOTIFY_INFORMATION) };
            let name_bytes = info.FileNameLength as usize;
            let name_start = offset + std::mem::offset_of!(FILE_NOTIFY_INFORMATION, FileName);
            if name_bytes.is_multiple_of(2)
                && name_start
                    .checked_add(name_bytes)
                    .is_some_and(|end| end <= byte_slice.len())
            {
                let u16_len = name_bytes / 2;
                let mut wide_name = Vec::with_capacity(u16_len);
                for chunk in byte_slice[name_start..name_start + name_bytes]
                    .as_chunks::<2>()
                    .0
                {
                    wide_name.push(u16::from_le_bytes(*chunk));
                }
                let rel = String::from_utf16_lossy(&wide_name);
                let abs = root.join(rel);
                if tx
                    .blocking_send((root.clone(), Some((info.Action, abs))))
                    .is_err()
                {
                    unsafe { CloseHandle(handle) };
                    return;
                }
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            offset = offset.saturating_add(info.NextEntryOffset as usize);
        }
    }

    unsafe { CloseHandle(handle) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index_delta::tests::{baseline, event};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let id = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root =
                std::env::temp_dir().join(format!("atlas_live_test_{}_{id}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn persists_and_publishes_with_no_storage_subscribers() {
        let sandbox = Fixture::new();
        let state = AppState::new_for_test("127.0.0.1".into(), 8742, sandbox.0.clone());
        assert_eq!(state.storage_delta_tx.receiver_count(), 0);
        let store = CheckpointStore::open(&sandbox.0).unwrap();
        let index = Arc::new(baseline());
        store.compact(&index).unwrap();
        let mut worker = VolumeWorker::new();
        worker.index = Some(index.clone());
        worker.folder_totals = DirectFolderTotals::from_index(&index);
        worker.report(&state, "Q:", Publication::Replace(index.clone()));
        let old = state.volume_snapshots.read();

        let create = event(23, 17, "new.txt", 110, 256, false);
        let patch =
            JournalPatch::prepare(&index, &[create], 120, |_, _| Some((42, 1, 1)), |_| false)
                .unwrap();
        worker.commit_batch(&state, &store, "Q:", patch, 1, Instant::now());

        let snapshot = state.volume_snapshots.read();
        assert!(snapshot.revision > old.revision);
        assert_eq!(snapshot.generation, old.generation);
        assert!(!old.volumes["Q:"].entries.contains_key(&23));
        assert_eq!(
            snapshot.volumes["Q:"].entries[&23].path,
            r"Q:\work\nested\new.txt"
        );
        let change = &snapshot.changes["Q:"][0];
        assert_eq!(
            (change.from, change.to, &*change.frns),
            (100, 120, [23].as_slice())
        );
        let (recovered, patch_count) = store.load(10, 20).unwrap().unwrap();
        assert_eq!(patch_count, 1);
        assert_eq!(recovered, *snapshot.volumes["Q:"]);
        store.compact(&recovered).unwrap();
        assert_eq!(store.load(10, 20).unwrap().unwrap(), (recovered, 0));
    }

    #[test]
    fn corrupt_patch_and_discontinuous_checkpoint_are_detected() {
        let sandbox = Fixture::new();
        let store = CheckpointStore::open(&sandbox.0).unwrap();
        let index = baseline();
        store.compact(&index).unwrap();
        let patch = JournalPatch::prepare(&index, &[], 120, |_, _| None, |_| false).unwrap();
        store.append(&index, &patch).unwrap();
        let patch_file = &store.matching_patches(&index).unwrap()[&100];
        fs::write(patch_file, br#"{"checksum":"bad","payload":"{}"}"#).unwrap();
        assert!(store.load(10, 20).is_err());
        fs::remove_file(patch_file).unwrap();

        let mut ahead = index.clone();
        ahead.last_usn = 120;
        let patch = JournalPatch::prepare(&ahead, &[], 130, |_, _| None, |_| false).unwrap();
        store.append(&ahead, &patch).unwrap();
        assert!(store.load(10, 20).is_err());
    }

    #[test]
    fn failed_write_keeps_snapshot_and_checkpoint() {
        let sandbox = Fixture::new();
        let state = AppState::new_for_test("127.0.0.1".into(), 8742, sandbox.0.clone());
        let store = CheckpointStore::open(&sandbox.0).unwrap();
        let index = Arc::new(baseline());
        store.compact(&index).unwrap();
        let blocking_dir = store
            .root
            .join("indexes")
            .join("vol_0000000a_usn_0000000000000014_100.update");
        fs::create_dir(blocking_dir).unwrap();
        let mut worker = VolumeWorker::new();
        worker.index = Some(index.clone());
        worker.folder_totals = DirectFolderTotals::from_index(&index);
        worker.report(&state, "Q:", Publication::Replace(index.clone()));
        let create = event(23, 17, "new.txt", 110, 256, false);
        let patch =
            JournalPatch::prepare(&index, &[create], 120, |_, _| Some((42, 1, 1)), |_| false)
                .unwrap();
        worker.commit_batch(&state, &store, "Q:", patch, 1, Instant::now());
        let snapshot = state.volume_snapshots.read();
        assert_eq!(
            snapshot.coverage["Q:"].reason.as_deref(),
            Some("checkpoint_write_failed")
        );
        assert!(Arc::ptr_eq(&index, &snapshot.volumes["Q:"]));
        assert_eq!(index.last_usn, 100);
    }

    #[test]
    fn scoped_watcher_indexes_small_files_renames_overflow_reconciles_and_persists() {
        let sandbox = Fixture::new();
        let data_dir = sandbox.0.join("data");
        let root = sandbox.0.join("user_docs");
        fs::create_dir_all(&root).unwrap();

        let tiny = root.join("tiny_alpha.txt");
        fs::write(&tiny, b"hello").unwrap();

        let mut watcher =
            ScopedWatcher::build_initial(&data_dir, std::slice::from_ref(&root), 10_000).unwrap();
        let drive = crate::search::drive_key(&root.to_string_lossy())
            .unwrap()
            .to_ascii_uppercase();
        assert!(watcher.volumes[&drive]
            .entries
            .values()
            .any(|e| e.name == "tiny_alpha.txt"));

        // Create another small file outside any largest_files summary and apply event.
        let added = root.join("tiny_beta.txt");
        fs::write(&added, b"world").unwrap();
        let added_frn = watcher.apply_event(
            windows_sys::Win32::Storage::FileSystem::FILE_ACTION_ADDED,
            &added,
            Instant::now(),
        );
        assert!(added_frn.is_some());
        assert!(watcher.volumes[&drive]
            .entries
            .values()
            .any(|e| e.name == "tiny_beta.txt"));

        // Rename tiny_alpha.txt -> tiny_alpha_renamed.txt
        let renamed = root.join("tiny_alpha_renamed.txt");
        fs::rename(&tiny, &renamed).unwrap();
        watcher.apply_event(
            windows_sys::Win32::Storage::FileSystem::FILE_ACTION_RENAMED_OLD_NAME,
            &tiny,
            Instant::now(),
        );
        watcher.apply_event(
            windows_sys::Win32::Storage::FileSystem::FILE_ACTION_RENAMED_NEW_NAME,
            &renamed,
            Instant::now(),
        );
        assert!(!watcher.volumes[&drive]
            .entries
            .values()
            .any(|e| e.name == "tiny_alpha.txt"));
        assert!(watcher.volumes[&drive]
            .entries
            .values()
            .any(|e| e.name == "tiny_alpha_renamed.txt"));

        // Simulate ERROR_NOTIFY_ENUM_DIR overflow by adding a file directly on disk then reconciling.
        let missed = root.join("tiny_after_overflow.txt");
        fs::write(&missed, b"overflow").unwrap();
        watcher.reconcile_root(&root, Instant::now());
        assert!(watcher.volumes[&drive]
            .entries
            .values()
            .any(|e| e.name == "tiny_after_overflow.txt"));

        // Persist and reload simulating service restart.
        watcher.save_all().unwrap();
        let reloaded =
            ScopedWatcher::build_initial(&data_dir, std::slice::from_ref(&root), 10_000).unwrap();
        assert!(reloaded.volumes[&drive]
            .entries
            .values()
            .any(|e| e.name == "tiny_after_overflow.txt"));
        assert!(reloaded.volumes[&drive]
            .entries
            .values()
            .any(|e| e.name == "tiny_alpha_renamed.txt"));

        // Publish and verify explicit partial coverage metadata.
        let state = AppState::new_for_test("127.0.0.1".into(), 8742, data_dir);
        reloaded.publish_to(&state.volume_snapshots);
        let snap = state.volume_snapshots.read();
        let cov = &snap.coverage[&drive];
        assert_eq!(cov.status, "partial");
        assert_eq!(cov.reason.as_deref(), Some("non_elevated_scoped_watch"));
        assert!(!cov.watched_roots.is_empty());
        assert!(cov.last_updated_ms.is_some());
    }
}

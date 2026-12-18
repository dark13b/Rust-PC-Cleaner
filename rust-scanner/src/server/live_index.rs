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

    fn compact(&self, index: &VolumeIndex) -> Result<(), ()> {
        let files = self.matching_patches(index).map_err(|_| ())?;
        // A new base at USN N supersedes every transaction starting before N.
        index.save(&self.root).map_err(|_| ())?;
        for (from, path) in files {
            if let Err(error) = fs::remove_file(path) {
                if from >= index.last_usn && error.kind() != io::ErrorKind::NotFound {
                    return Err(());
                }
            }
        }
        Ok(())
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
        self.coverage.last_updated_ms = Some(epoch_ms());
        self.coverage.publish_elapsed_ms = Some(start.elapsed().as_millis() as u64);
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
        store
            .compact(&index)
            .map_err(|_| "checkpoint_write_failed")?;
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
            if store.compact(&index).is_ok() {
                self.patches = 0;
            } else {
                self.fail(state, drive, "checkpoint_compaction_failed", false);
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
    if !mft::is_elevated() {
        state
            .volume_snapshots
            .worker_status_set("elevation_required");
        return None;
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
}

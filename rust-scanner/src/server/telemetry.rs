use super::{round_dp, AppState};
use crate::collectors::query_nvidia_smi_live;
use crate::index::{FolderSizeDelta, VolumeIndex};
use crate::mft;
use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use chrono::Utc;
use futures_core::Stream;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;
use sysinfo::{Networks, System};
use tokio::sync::{broadcast, mpsc};
pub(super) struct LiveTelemetryState {
    pub(super) sys: System,
    pub(super) networks: Networks,
    pub(super) last_disk_io: Option<(u64, u64)>,
    pub(super) last_tick: Instant,
}

/// Samples cumulative Windows physical-disk `(bytes_read, bytes_written)` via
/// `IOCTL_DISK_PERFORMANCE` across `\\.\PhysicalDrive0..15` (unprivileged, WMI-free).
#[cfg(windows)]
pub(super) fn sample_windows_disk_io_bytes() -> Option<(u64, u64)> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Ioctl::{DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE};
    use windows_sys::Win32::System::IO::DeviceIoControl;

    let mut total_read: u64 = 0;
    let mut total_written: u64 = 0;
    let mut any_ok = false;
    let mut consecutive_misses = 0u8;

    for idx in 0..16u32 {
        let dev = format!(r"\\.\PhysicalDrive{}", idx);
        let wide: Vec<u16> = OsStr::new(&dev)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0, // metadata/IOCTL query without requiring admin write access
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            consecutive_misses += 1;
            if consecutive_misses >= 4 {
                break;
            }
            continue;
        }
        consecutive_misses = 0;

        let mut perf: DISK_PERFORMANCE = unsafe { std::mem::zeroed() };
        let mut bytes_returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_DISK_PERFORMANCE,
                std::ptr::null(),
                0,
                (&mut perf as *mut DISK_PERFORMANCE).cast(),
                std::mem::size_of::<DISK_PERFORMANCE>() as u32,
                &mut bytes_returned,
                std::ptr::null_mut(),
            )
        };
        unsafe { CloseHandle(handle) };

        if ok != 0 {
            any_ok = true;
            if perf.BytesRead > 0 {
                total_read = total_read.saturating_add(perf.BytesRead as u64);
            }
            if perf.BytesWritten > 0 {
                total_written = total_written.saturating_add(perf.BytesWritten as u64);
            }
        }
    }

    if any_ok {
        Some((total_read, total_written))
    } else {
        None
    }
}

#[cfg(not(windows))]
pub(super) fn sample_windows_disk_io_bytes() -> Option<(u64, u64)> {
    None
}

/// Computes `(disk_read_mb_s, disk_write_mb_s)` from consecutive cumulative byte counters.
/// Safely returns `(0.0, 0.0)` on initial sample, missing counters, non-positive interval,
/// or counter wraparound/reset (`curr < prev`).
pub fn compute_disk_throughput_mb_s(
    prev: Option<(u64, u64)>,
    curr: Option<(u64, u64)>,
    dt_secs: f64,
) -> (f64, f64) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return (0.0, 0.0);
    }
    let (Some((pr, pw)), Some((cr, cw))) = (prev, curr) else {
        return (0.0, 0.0);
    };
    let dr = cr.saturating_sub(pr);
    let dw = cw.saturating_sub(pw);
    let read_mb_s = round_dp((dr as f64) / 1_048_576.0 / dt_secs, 3).max(0.0);
    let write_mb_s = round_dp((dw as f64) / 1_048_576.0 / dt_secs, 3).max(0.0);
    (read_mb_s, write_mb_s)
}

struct MpscSseStream(mpsc::Receiver<Result<Event, Infallible>>);

impl Stream for MpscSseStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

/// Broadcasts incremental folder deltas to all subscribed `/api/storage/stream` SSE clients.
pub fn broadcast_folder_deltas(
    tx: &broadcast::Sender<FolderSizeDelta>,
    deltas: Vec<FolderSizeDelta>,
) -> usize {
    let mut sent = 0usize;
    for delta in deltas {
        if tx.send(delta).is_ok() {
            sent += 1;
        }
    }
    sent
}

/// Spawns a background NTFS USN Journal delta producer that polls fixed NTFS volumes
/// and broadcasts live `FolderSizeDelta` updates to `/api/storage/stream`.
/// Returns `None` (graceful degradation) when not running elevated.
pub fn spawn_usn_delta_producer(state: Arc<AppState>) -> Option<tokio::task::JoinHandle<()>> {
    if !mft::is_elevated() {
        return None;
    }

    Some(tokio::spawn(async move {
        struct WatchedVolume {
            drive: String,
            index: VolumeIndex,
        }

        let data_dir = state.data_dir.clone();
        let mut watched: Vec<WatchedVolume> = tokio::task::spawn_blocking(move || {
            let mut vols = Vec::new();
            for letter in b'C'..=b'Z' {
                let drive = format!("{}:\\", letter as char);
                let Ok(vol) = mft::query_volume_info(&drive) else {
                    continue;
                };
                if !vol.is_ntfs {
                    continue;
                }
                let Ok(journal) = mft::query_usn_journal(&drive) else {
                    continue;
                };
                let index = VolumeIndex::load(&data_dir, vol.volume_serial, journal.journal_id)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| VolumeIndex {
                        version: 1,
                        volume_serial: vol.volume_serial,
                        journal_id: journal.journal_id,
                        last_usn: journal.next_usn,
                        drive_root: vol.root_path.clone(),
                        updated_at_unix: mft::unix_now_secs(),
                        entries: std::collections::HashMap::new(),
                    });
                vols.push(WatchedVolume { drive, index });
            }
            vols
        })
        .await
        .unwrap_or_default();

        if watched.is_empty() {
            return;
        }

        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(2));
        loop {
            ticker.tick().await;
            if state.storage_delta_tx.receiver_count() == 0 {
                continue;
            }

            let polled = tokio::task::spawn_blocking(move || {
                let mut out_deltas: Vec<FolderSizeDelta> = Vec::new();
                let mut surviving = Vec::with_capacity(watched.len());
                for mut w in watched {
                    match mft::read_usn_deltas(
                        &w.drive,
                        w.index.journal_id,
                        w.index.last_usn,
                        mft::DEFAULT_MAX_USN_DELTAS,
                    ) {
                        Ok((deltas, new_usn)) => {
                            if !deltas.is_empty() {
                                let summary = w.index.apply_deltas(
                                    &deltas,
                                    new_usn,
                                    mft::resolve_file_metadata,
                                );
                                out_deltas.extend(summary.folder_deltas);
                            } else if new_usn > w.index.last_usn {
                                w.index.last_usn = new_usn;
                            }
                            surviving.push(w);
                        }
                        Err(mft::MftError::JournalChanged | mft::MftError::DeltasTooLarge(_)) => {
                            if let Ok(j) = mft::query_usn_journal(&w.drive) {
                                w.index.journal_id = j.journal_id;
                                w.index.last_usn = j.next_usn;
                                surviving.push(w);
                            }
                        }
                        Err(
                            mft::MftError::NotElevated
                            | mft::MftError::NotNtfs(_)
                            | mft::MftError::JournalNotActive,
                        ) => {
                            // Gracefully drop volume if USN is unavailable
                        }
                        Err(_) => {
                            surviving.push(w);
                        }
                    }
                }
                (surviving, out_deltas)
            })
            .await;

            match polled {
                Ok((surviving, deltas)) => {
                    watched = surviving;
                    if !deltas.is_empty() {
                        broadcast_folder_deltas(&state.storage_delta_tx, deltas);
                    }
                    if watched.is_empty() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }))
}

/// WS12 #9: Live treemap SSE stream (`/api/storage/stream`), protected by WS1
/// token, Host, and Origin/Sec-Fetch-Site middleware.
pub(super) async fn api_storage_stream(
    State(state): State<Arc<AppState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(64);
    let mut delta_rx = state.storage_delta_tx.subscribe();
    let usn_active = mft::is_elevated();

    let init_payload = json!({
        "usn_active": usn_active,
        "stream": "storage_deltas",
        "timestamp": Utc::now().to_rfc3339(),
    });
    let _ = tx.try_send(Ok(Event::default()
        .event("status")
        .data(init_payload.to_string())));

    tokio::spawn(async move {
        loop {
            match delta_rx.recv().await {
                Ok(delta) => {
                    if let Ok(payload) = serde_json::to_string(&delta) {
                        if tx
                            .send(Ok(Event::default().event("delta").data(payload)))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    Sse::new(MpscSseStream(rx)).keep_alive(KeepAlive::default())
}

pub(super) async fn api_live_telemetry(State(state): State<Arc<AppState>>) -> Json<Value> {
    let res = tokio::task::spawn_blocking(move || {
        let mut tel = state.telemetry.lock().unwrap_or_else(|e| e.into_inner());
        let dt = tel.last_tick.elapsed().as_secs_f64().max(0.2);
        tel.sys.refresh_cpu_usage();
        tel.sys.refresh_memory();
        tel.networks.refresh(true);
        tel.last_tick = Instant::now();

        let cpu_pct = round_dp(tel.sys.global_cpu_usage() as f64, 1);
        let ram_used = tel.sys.used_memory();
        let ram_total = tel.sys.total_memory().max(1);
        let ram_pct = round_dp((ram_used as f64) / (ram_total as f64) * 100.0, 1);
        let swap_used = tel.sys.used_swap();
        let swap_total = tel.sys.total_swap();
        let swap_pct = if swap_total > 0 {
            round_dp((swap_used as f64) / (swap_total as f64) * 100.0, 1)
        } else {
            0.0
        };

        let curr_disk_io = sample_windows_disk_io_bytes();
        let (disk_read_mb_s, disk_write_mb_s) =
            compute_disk_throughput_mb_s(tel.last_disk_io, curr_disk_io, dt);
        tel.last_disk_io = curr_disk_io;

        let (net_rx, net_tx): (u64, u64) =
            tel.networks.iter().fold((0u64, 0u64), |(rx, tx), (_, d)| {
                (rx + d.received(), tx + d.transmitted())
            });

        let recv_mb_s = round_dp((net_rx as f64) / 1_048_576.0 / dt, 3).max(0.0);
        let sent_mb_s = round_dp((net_tx as f64) / 1_048_576.0 / dt, 3).max(0.0);

        drop(tel);
        let gpu = query_nvidia_smi_live();

        json!({
            "timestamp": Utc::now().to_rfc3339(),
            "cpu_percent": cpu_pct,
            "ram_percent": ram_pct,
            "ram_used_gb": round_dp((ram_used as f64) / 1_073_741_824.0, 2),
            "ram_total_gb": round_dp((ram_total as f64) / 1_073_741_824.0, 2),
            "swap_percent": swap_pct,
            "disk_read_mb_s": disk_read_mb_s,
            "disk_write_mb_s": disk_write_mb_s,
            "net_recv_mb_s": recv_mb_s,
            "net_sent_mb_s": sent_mb_s,
            "gpu": gpu,
        })
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(res)
}

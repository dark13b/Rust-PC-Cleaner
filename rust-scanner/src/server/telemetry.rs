use super::{round_dp, AppState};
use crate::collectors::query_nvidia_smi_live;
use crate::index::FolderSizeDelta;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use futures_core::Stream;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use sysinfo::{Networks, System};
use tokio::sync::{broadcast, mpsc};

const TELEMETRY_CACHE_TTL: Duration = Duration::from_secs(1);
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

fn storage_status(state: &AppState, reason: Option<&str>, reset: bool) -> Event {
    let snapshot = state.volume_snapshots.read();
    let payload = json!({
        "usn_active": snapshot.coverage.values().any(|volume| matches!(volume.status, "ready" | "partial") && volume.checkpoint_usn.is_some()),
        "stream": "storage_deltas",
        "timestamp": Utc::now().to_rfc3339(),
        "reason": reason,
        "worker": state.volume_snapshots.worker_status(),
        "generation": snapshot.generation,
        "revision": snapshot.revision,
        "coverage": snapshot.coverage,
        "reset": reset,
    });
    Event::default().event("status").data(payload.to_string())
}

/// WS12 #9: Live treemap SSE stream (`/api/storage/stream`), protected by WS1
/// token, Host, and Origin/Sec-Fetch-Site middleware, with bounded concurrent streams.
pub(super) async fn api_storage_stream(State(state): State<Arc<AppState>>) -> Response {
    let Ok(permit) = Arc::clone(&state.sse_permits).try_acquire_owned() else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "Too many concurrent storage stream connections"})),
        )
            .into_response();
    };
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(64);
    let mut delta_rx = state.storage_delta_tx.subscribe();
    let mut status_rx = state.volume_snapshots.subscribe();
    let mut resets = status_rx.borrow_and_update().resets;
    let _ = tx.try_send(Ok(storage_status(&state, None, false)));

    tokio::spawn(async move {
        let _permit = permit;
        loop {
            let event = tokio::select! {
                biased;
                _ = tx.closed() => break,
                changed = status_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let notice = *status_rx.borrow_and_update();
                    if notice.resets != resets {
                        resets = notice.resets;
                        delta_rx = state.storage_delta_tx.subscribe();
                        storage_status(&state, Some("live_coverage_changed"), true)
                    } else {
                        let snapshot = state.volume_snapshots.read();
                        Event::default().event("revision").data(json!({
                            "generation": snapshot.generation,
                            "revision": snapshot.revision,
                        }).to_string())
                    }
                }
                received = delta_rx.recv() => match received {
                    Ok(delta) => {
                        let Ok(payload) = serde_json::to_string(&delta) else { continue; };
                        Event::default().event("delta").data(payload)
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        delta_rx = state.storage_delta_tx.subscribe();
                        storage_status(&state, Some("subscriber_lag"), true)
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            };
            if tx.send(Ok(event)).await.is_err() {
                break;
            }
        }
    });

    Sse::new(MpscSseStream(rx))
        .keep_alive(KeepAlive::default())
        .into_response()
}

pub(super) async fn api_index_diagnostics(State(state): State<Arc<AppState>>) -> Json<Value> {
    let snapshot = state.volume_snapshots.read();
    let overlay_by_volume = super::volume_cache::overlay_entries_by_volume(&state);
    let total_overlay_entries: usize = overlay_by_volume.values().sum();
    Json(json!({
        "worker": state.volume_snapshots.worker_status(),
        "generation": snapshot.generation,
        "revision": snapshot.revision,
        "coverage": snapshot.coverage,
        "activity": state.volume_snapshots.activity(),
        "overlay_entries": overlay_by_volume,
        "total_overlay_entries": total_overlay_entries,
        "peak_working_set_bytes": crate::index::process_peak_working_set_bytes(),
    }))
}

pub(super) async fn api_live_telemetry(State(state): State<Arc<AppState>>) -> Json<Value> {
    if let Some((captured_at, cached)) = state
        .telemetry_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        if captured_at.elapsed() < TELEMETRY_CACHE_TTL {
            return Json(cached.clone());
        }
    }

    let st = Arc::clone(&state);
    let res = tokio::task::spawn_blocking(move || {
        let mut tel = st.telemetry.lock().unwrap_or_else(|e| e.into_inner());
        // Double-check cache under telemetry lock to coalesce concurrent requests and
        // prevent spawning unbounded parallel `nvidia-smi` subprocesses.
        if let Some((captured_at, cached)) = st
            .telemetry_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            if captured_at.elapsed() < TELEMETRY_CACHE_TTL {
                return cached.clone();
            }
        }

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
                (
                    rx.saturating_add(d.received()),
                    tx.saturating_add(d.transmitted()),
                )
            });

        let recv_mb_s = round_dp((net_rx as f64) / 1_048_576.0 / dt, 3).max(0.0);
        let sent_mb_s = round_dp((net_tx as f64) / 1_048_576.0 / dt, 3).max(0.0);

        let gpu = query_nvidia_smi_live();
        drop(tel);

        let payload = json!({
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
        });
        *st.telemetry_cache.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((Instant::now(), payload.clone()));
        payload
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(res)
}

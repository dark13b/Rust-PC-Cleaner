use super::fs_meta::{read_dir_fast, should_skip_cloud_placeholder, FILE_ATTRIBUTE_REPARSE_POINT};
use crate::mft;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
// ============================================================================
// WS6 #6 â€” Benchmark CLI (`atlas --bench <drive>`)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchmarkBackendStats {
    pub backend: String,
    pub status: String,
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub elapsed_seconds: f64,
    pub files_per_sec: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BenchmarkReport {
    pub target: String,
    pub elevated: bool,
    pub rayon: BenchmarkBackendStats,
    pub mft: BenchmarkBackendStats,
}

impl BenchmarkReport {
    pub fn format_report(&self) -> String {
        let mut out = String::new();
        out.push_str("================================================================\n");
        out.push_str(&format!(
            "  ATLAS Scanner Benchmark â€” Target: {}\n",
            self.target
        ));
        out.push_str(&format!(
            "  Elevated: {}\n",
            if self.elevated {
                "yes (Administrator)"
            } else {
                "no (standard user)"
            }
        ));
        out.push_str("================================================================\n");
        out.push_str(&format!(
            "  [rayon]  status={} | files={} | dirs={} | {:.3} s | {:.0} files/s\n",
            self.rayon.status,
            self.rayon.files,
            self.rayon.dirs,
            self.rayon.elapsed_seconds,
            self.rayon.files_per_sec
        ));
        out.push_str(&format!(
            "  [mft]    status={} | files={} | dirs={} | {:.3} s | {:.0} files/s\n",
            self.mft.status,
            self.mft.files,
            self.mft.dirs,
            self.mft.elapsed_seconds,
            self.mft.files_per_sec
        ));
        out.push_str("================================================================");
        out
    }
}

fn bench_rayon_walk(root: &Path) -> BenchmarkBackendStats {
    let t0 = Instant::now();
    let files = AtomicU64::new(0);
    let dirs = AtomicU64::new(0);
    let bytes = AtomicU64::new(0);

    fn walk(dir: PathBuf, depth: usize, files: &AtomicU64, dirs: &AtomicU64, bytes: &AtomicU64) {
        let Ok((entries, _partial_err)) = read_dir_fast(&dir) else {
            return;
        };
        let mut subdirs = Vec::new();
        let mut local_files = 0u64;
        let mut local_dirs = 0u64;
        let mut local_bytes = 0u64;
        for entry in entries {
            let attrs = entry.attributes;
            if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                continue;
            }
            if entry.is_dir() {
                local_dirs += 1;
                subdirs.push(dir.join(&entry.file_name));
            } else {
                if should_skip_cloud_placeholder(attrs) {
                    continue;
                }
                local_files += 1;
                local_bytes += entry.size;
            }
        }
        if local_files > 0 {
            files.fetch_add(local_files, Ordering::Relaxed);
            bytes.fetch_add(local_bytes, Ordering::Relaxed);
        }
        if local_dirs > 0 {
            dirs.fetch_add(local_dirs, Ordering::Relaxed);
        }
        if depth < 5 && subdirs.len() > 1 {
            subdirs.into_par_iter().for_each(|sd| {
                walk(sd, depth + 1, files, dirs, bytes);
            });
        } else {
            for sd in subdirs {
                walk(sd, depth + 1, files, dirs, bytes);
            }
        }
    }

    walk(root.to_path_buf(), 0, &files, &dirs, &bytes);
    let elapsed = t0.elapsed().as_secs_f64().max(0.000_001);
    let f = files.load(Ordering::Relaxed);
    BenchmarkBackendStats {
        backend: "rayon_walk".to_string(),
        status: "ok".to_string(),
        files: f,
        dirs: dirs.load(Ordering::Relaxed),
        bytes: bytes.load(Ordering::Relaxed),
        elapsed_seconds: elapsed,
        files_per_sec: (f as f64) / elapsed,
    }
}

/// Benchmarks both the rayon parallel walker and the NTFS MFT reader on `target` (e.g. `"C:\\"`).
/// Gracefully reports non-elevated or non-NTFS status for MFT instead of failing.
pub fn benchmark_drive(target: &str) -> BenchmarkReport {
    let elevated = mft::is_elevated();
    let normalized_path = if target.len() == 2 && target.ends_with(':') {
        format!("{}\\", target)
    } else {
        target.to_string()
    };

    let rayon_stats = bench_rayon_walk(Path::new(&normalized_path));

    // MFT enumeration operates on an entire volume. Never compare a
    // directory walk with every record on its containing drive.
    let volume_root = matches!(
        normalized_path.as_bytes(),
        [drive, b':', b'\\' | b'/'] if drive.is_ascii_alphabetic()
    );
    let mft_stats = if !volume_root || !elevated {
        BenchmarkBackendStats {
            backend: "mft_usn".to_string(),
            status: if volume_root {
                "skipped (not elevated - run as Administrator for MFT)"
            } else {
                "skipped (MFT requires a drive root)"
            }
            .to_string(),
            files: 0,
            dirs: 0,
            bytes: 0,
            elapsed_seconds: 0.0,
            files_per_sec: 0.0,
        }
    } else {
        match mft::enumerate_mft(&normalized_path) {
            Ok(res) => {
                let elapsed = (res.elapsed_ms as f64 / 1000.0).max(0.000_001);
                let mut f = 0u64;
                let mut d = 0u64;
                let mut b = 0u64;
                for e in &res.entries {
                    if e.is_dir {
                        d += 1;
                    } else {
                        f += 1;
                        b = b.saturating_add(e.allocated_size);
                    }
                }
                BenchmarkBackendStats {
                    backend: "mft_usn".to_string(),
                    status: "ok".to_string(),
                    files: f,
                    dirs: d,
                    bytes: b,
                    elapsed_seconds: elapsed,
                    files_per_sec: (f as f64) / elapsed,
                }
            }
            Err(e) => BenchmarkBackendStats {
                backend: "mft_usn".to_string(),
                status: format!("skipped ({})", e),
                files: 0,
                dirs: 0,
                bytes: 0,
                elapsed_seconds: 0.0,
                files_per_sec: 0.0,
            },
        }
    };

    BenchmarkReport {
        target: normalized_path,
        elevated,
        rayon: rayon_stats,
        mft: mft_stats,
    }
}

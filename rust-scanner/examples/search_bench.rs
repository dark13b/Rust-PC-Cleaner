//! Deterministic, synthetic full-corpus baseline. Never reads user files.
//! cargo run --locked --release --example search_bench -- 1000000 1000 5
//! cargo run --locked --release --example search_bench -- --assert
//! cargo run --locked --release --example search_bench -- --move-burst
use atlas_scanner::index::{
    process_peak_working_set_bytes, IndexedEntry, VolumeEntries, VolumeIndex, INDEX_VERSION,
};
use atlas_scanner::index_children::DirectoryIndex;
use atlas_scanner::search::{SearchIndex, SearchQuery, SearchRow};
use serde_json::{json, Value};
use std::{
    collections::{BinaryHeap, HashSet},
    time::Instant,
};

#[derive(Clone, Debug)]
struct Row {
    name: String,
    path: String,
}

fn corpus(n: usize) -> Vec<Row> {
    let extensions = ["rvt", "blend", "dwg", "png", "pdf", "txt"];
    (0..n)
        .map(|i| {
            let key = i.wrapping_mul(7919) % 999983;
            let stem = match i % 11 {
                0 => "حسن",
                1 => "تصميم",
                2 | 3 => "project",
                4 => "render, final",
                _ => "asset",
            };
            let name = format!("{stem}-{key:06}.{}", extensions[i % extensions.len()]);
            let path = format!("e:\\work\\{:05}\\{name}", i / 100);
            Row { name, path }
        })
        .collect()
}

fn cases(count: usize) -> Vec<String> {
    (0..count)
        .map(|i| {
            let k = i.wrapping_mul(7919) % 999983;
            match i % 10 {
                0 => "حسن".into(),
                1 => "pr".into(),
                2 => "e".into(),
                3 => format!("\\{:05}\\", i % 100),
                4 => "nder, fi".into(),
                5 => format!("missing-{k}"),
                6 => "تصميم".into(),
                7 => format!("{k:06}"),
                8 => "project".into(),
                _ => "blend".into(),
            }
        })
        .collect()
}

// Independent exhaustive reference, bounded top-k, deterministic synthetic identities.
// Paths in this fixture are unique, lower-case and already normalized.
fn reference(rows: &[Row], q: &str) -> Vec<usize> {
    let mut best = BinaryHeap::with_capacity(51);
    for (id, row) in rows.iter().enumerate() {
        let rank = if row.name == q {
            0
        } else if row.name.starts_with(q) {
            1
        } else if row.name.contains(q) {
            2
        } else if row.path.contains(q) {
            3
        } else {
            continue;
        };
        let candidate = (rank, row.path.as_str(), id);
        if best.len() < 50 {
            best.push(candidate);
        } else if Some(&candidate) < best.peek() {
            *best.peek_mut().unwrap() = candidate;
        }
    }
    best.into_sorted_vec().into_iter().map(|k| k.2).collect()
}

fn percentile_at(us: &[u128], p: usize) -> u128 {
    if us.is_empty() {
        return 0;
    }
    us[(us.len() * p).div_ceil(100) - 1]
}

fn percentiles(mut us: Vec<u128>) -> (Value, u128) {
    us.sort_unstable();
    let p95 = percentile_at(&us, 95);
    (
        json!({"p50_us": percentile_at(&us, 50), "p95_us": p95, "p99_us": percentile_at(&us, 99)}),
        p95,
    )
}

fn sample(queries: &[String], search: impl Fn(&str) -> Vec<usize>) -> (Value, u128) {
    let mut digest = blake3::Hasher::new();
    let mut latencies = Vec::with_capacity(queries.len());
    for query in queries {
        let start = Instant::now();
        let ids = search(query);
        latencies.push(start.elapsed().as_micros());
        digest.update(&(ids.len() as u64).to_le_bytes());
        for id in ids {
            digest.update(&(id as u64).to_le_bytes());
        }
    }
    let (latency, p95_us) = percentiles(latencies);
    (
        json!({"latency": latency, "ordered_ids": digest.finalize().to_hex().to_string()}),
        p95_us,
    )
}

fn measure_delta_to_search_ms(base: &SearchIndex, rows_len: usize) -> u128 {
    let unique_name = "atlas-live-delta-probe-9f8e7d.rvt";
    let unique_id = rows_len.to_string();
    let started = Instant::now();
    let hidden = HashSet::new();
    let overlay = SearchIndex::new(vec![SearchRow {
        id: unique_id.clone(),
        name: unique_name.to_string(),
        path: format!("e:\\work\\delta\\{unique_name}"),
        is_dir: false,
        size_bytes: 123,
        mtime: 456,
    }]);
    let query = SearchQuery::parse(unique_name, "").unwrap();
    let page = SearchIndex::search_many([(base, Some(&hidden)), (&overlay, None)], &query, 0, 10);
    let elapsed_ms = started.elapsed().as_millis();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, unique_id);
    elapsed_ms
}

fn build_volume(rows: &[Row]) -> VolumeIndex {
    let mut entries: VolumeEntries = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let frn = i as u64 + 1;
            (
                frn,
                IndexedEntry {
                    frn,
                    parent_frn: 0,
                    name: row.name.clone(),
                    path: row.path.clone(),
                    is_dir: false,
                    attributes: 0,
                    allocated_size: 1,
                    mtime: 0,
                    ctime: 0,
                    in_recycle_bin: false,
                },
            )
        })
        .collect();
    if entries.is_empty() {
        let _ = &mut entries;
    }
    VolumeIndex {
        version: INDEX_VERSION,
        volume_serial: 1,
        journal_id: 1,
        last_usn: 0,
        drive_root: "e:\\".into(),
        updated_at_unix: 0,
        entries,
    }
}

fn folders(rows: &[Row]) -> Value {
    let volume = build_volume(rows);
    let index = DirectoryIndex::new(&volume);
    let mut indexed_times = vec![];
    let mut times = vec![];
    for _ in 0..5 {
        let start = Instant::now();
        let (_, children) = volume.list_direct_children("e:\\work\\00000", 50);
        times.push(start.elapsed().as_micros());
        let start = Instant::now();
        let (_, actual) = index.list_direct_children("e:\\work\\00000", 50).unwrap();
        indexed_times.push(start.elapsed().as_micros());
        assert_eq!(actual, children);
        assert_eq!(children.len(), 50.min(volume.entries.len()));
    }
    json!({"linear": percentiles(times).0, "indexed": percentiles(indexed_times).0})
}

fn move_burst_report(dir_count: u64, files_per_dir: u64) -> Value {
    let mut entries = VolumeEntries::default();
    entries.insert(
        10,
        IndexedEntry {
            frn: 10,
            parent_frn: 5,
            name: "src_root".into(),
            path: r"e:\src_root".into(),
            is_dir: true,
            attributes: 0,
            allocated_size: 0,
            mtime: 1,
            ctime: 1,
            in_recycle_bin: false,
        },
    );
    let mut next_frn = 100u64;
    let mut total_bytes = 0u64;
    for d in 0..dir_count {
        let dir_frn = next_frn;
        next_frn += 1;
        entries.insert(
            dir_frn,
            IndexedEntry {
                frn: dir_frn,
                parent_frn: 10,
                name: format!("d_{d:04}"),
                path: format!(r"e:\src_root\d_{d:04}"),
                is_dir: true,
                attributes: 0,
                allocated_size: 0,
                mtime: 1,
                ctime: 1,
                in_recycle_bin: false,
            },
        );
        for f in 0..files_per_dir {
            let file_frn = next_frn;
            next_frn += 1;
            let sz = 1024 + (d + f) * 13;
            total_bytes += sz;
            entries.insert(
                file_frn,
                IndexedEntry {
                    frn: file_frn,
                    parent_frn: dir_frn,
                    name: format!("file_{f}.bin"),
                    path: format!(r"e:\src_root\d_{d:04}\file_{f}.bin"),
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
    let mut vol = VolumeIndex {
        version: INDEX_VERSION,
        volume_serial: 0xBEEF,
        journal_id: 7,
        last_usn: 100,
        drive_root: "e:\\".into(),
        updated_at_unix: 1,
        entries,
    };
    let start = Instant::now();
    let old_prefix = r"e:\src_root";
    let new_prefix = r"e:\dst_root";
    let mut updates = Vec::new();
    for e in vol.entries.values() {
        if e.frn == 10 {
            let mut m = e.clone();
            m.name = "dst_root".into();
            m.path = new_prefix.into();
            updates.push(m);
        } else if let Some(tail) = e.path.strip_prefix(old_prefix) {
            let mut m = e.clone();
            m.path = format!("{new_prefix}{tail}");
            updates.push(m);
        }
    }
    for m in updates {
        vol.entries.insert(m.frn, m);
    }
    vol.last_usn = 200;
    let move_ms = start.elapsed().as_millis();

    let moved_bytes: u64 = vol
        .entries
        .values()
        .filter(|e| !e.is_dir && e.path.starts_with(r"e:\dst_root\"))
        .map(|e| e.allocated_size)
        .sum();
    assert_eq!(moved_bytes, total_bytes);

    let tmp = std::env::temp_dir().join(format!(
        "atlas_bench_compact_{}_{}",
        std::process::id(),
        dir_count
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    let compact_start = Instant::now();
    let (_, written_bytes) = vol.save_with_stats(&tmp).unwrap();
    let compact_ms = compact_start.elapsed().as_millis();
    let reloaded = VolumeIndex::load(&tmp, vol.volume_serial, vol.journal_id)
        .unwrap()
        .unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
    assert_eq!(vol.content_hash(), reloaded.content_hash());

    json!({
        "dirs": dir_count,
        "files": dir_count * files_per_dir,
        "move_ms": move_ms,
        "compact_ms": compact_ms,
        "checkpoint_write_bytes": written_bytes,
        "peak_working_set_bytes": process_peak_working_set_bytes(),
        "content_hash_match": true,
        "moved_bytes_match": true,
    })
}

fn run_bench(n: usize, count: usize, rounds: usize, assert_invariants: bool) -> Value {
    let rows = corpus(n);
    let queries = cases(count);
    let miss_queries: Vec<String> = (0..count.min(200))
        .map(|i| format!("never-present-token-{i:06}"))
        .collect();
    std::hint::black_box(reference(&rows, &queries[0]));

    let build = Instant::now();
    let index = SearchIndex::new(
        rows.iter()
            .enumerate()
            .map(|(id, r)| SearchRow {
                id: id.to_string(),
                name: r.name.clone(),
                path: r.path.clone(),
                is_dir: false,
                size_bytes: 1,
                mtime: 0,
            })
            .collect(),
    );
    let build_ms = build.elapsed().as_millis();
    let delta_to_search_ms = measure_delta_to_search_ms(&index, rows.len());

    let linear = || sample(&queries, |q| reference(&rows, q));
    let indexed = || {
        sample(&queries, |q| {
            let query = SearchQuery::parse(q, "").unwrap();
            index
                .search(&query, 0, 50)
                .items
                .iter()
                .map(|r| r.id.parse().unwrap())
                .collect()
        })
    };
    std::hint::black_box(index.search(&SearchQuery::parse(&queries[0], "").unwrap(), 0, 50));

    let mut runs = Vec::new();
    let mut best_linear_p95 = 0u128;
    let mut worst_indexed_p95 = 0u128;
    for i in 0..rounds {
        let ((a, lin_p95), (b, idx_p95)) = if i % 2 == 0 {
            (linear(), indexed())
        } else {
            let b = indexed();
            (linear(), b)
        };
        assert_eq!(
            a["ordered_ids"], b["ordered_ids"],
            "indexed and reference search diverged"
        );
        best_linear_p95 = best_linear_p95.max(lin_p95);
        worst_indexed_p95 = worst_indexed_p95.max(idx_p95);
        runs.push(json!({"linear": a, "indexed": b}));
    }

    let (miss_sample, miss_p95_us) = sample(&miss_queries, |q| {
        let query = SearchQuery::parse(q, "").unwrap();
        index
            .search(&query, 0, 50)
            .items
            .iter()
            .map(|r| r.id.parse().unwrap())
            .collect()
    });
    let speedup = if worst_indexed_p95 == 0 {
        f64::INFINITY
    } else {
        best_linear_p95 as f64 / worst_indexed_p95 as f64
    };

    if assert_invariants {
        assert!(
            worst_indexed_p95 < 100_000,
            "warm P95 search latency {} us exceeded 100 ms",
            worst_indexed_p95
        );
        assert!(
            delta_to_search_ms <= 250,
            "delta-to-search latency {} ms exceeded 250 ms",
            delta_to_search_ms
        );
        assert!(
            speedup >= 10.0,
            "warm speedup {:.2}x below 10x target (linear P95 {} us vs indexed P95 {} us)",
            speedup,
            best_linear_p95,
            worst_indexed_p95
        );
    }

    drop(index);
    json!({
        "fixture": "atlas-v1",
        "rows": n,
        "queries": count,
        "rounds": rounds,
        "runs": runs,
        "index_build_ms": build_ms,
        "delta_to_search_ms": delta_to_search_ms,
        "miss_p95_us": miss_p95_us,
        "miss_sample": miss_sample,
        "warm_speedup_x": speedup,
        "peak_working_set_bytes": process_peak_working_set_bytes(),
        "folder": folders(&rows),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--move-burst") {
        println!("{}", move_burst_report(200, 10));
        return;
    }
    if args.iter().any(|a| a == "--scaling") {
        let mut results = Vec::new();
        for rows in [100_000usize, 500_000] {
            results.push(run_bench(rows, 200, 2, false));
        }
        println!(
            "{}",
            json!({
                "scaling": results,
                "move_burst": move_burst_report(200, 10),
            })
        );
        return;
    }
    let assert_mode = args.iter().any(|a| a == "--assert");
    let nums: Vec<usize> = args
        .iter()
        .filter(|a| !a.starts_with("--"))
        .map(|s| s.parse::<usize>().expect("integer"))
        .collect();
    let (n, count, rounds) = if assert_mode && nums.is_empty() {
        (50_000, 1_000, 5)
    } else {
        (
            nums.first().copied().unwrap_or(10_000),
            nums.get(1).copied().unwrap_or(20),
            nums.get(2).copied().unwrap_or(2),
        )
    };
    assert!(n > 0 && count > 0 && rounds > 0);
    println!("{}", run_bench(n, count, rounds, assert_mode));
}

#[test]
fn includes_small_file_beyond_dashboard_summary_and_keeps_stable_order() {
    let rows = corpus(350);
    let q = &rows[310].name;
    assert_eq!(reference(&rows, q), vec![310]);
    let mut expected: Vec<_> = (0..350)
        .filter(|&i| rows[i].name.starts_with("حسن"))
        .collect();
    expected.sort_by_key(|&i| &rows[i].path);
    assert_eq!(reference(&rows, "حسن"), expected);
    assert!(reference(&rows, "missing").is_empty());
}

#[test]
fn enforces_search_latency_speedup_delta_and_digest_invariants() {
    // 5 rounds × 1,000 queries on synthetic corpus; verifies all 4 #73 invariants.
    let report = run_bench(25_000, 1_000, 5, true);
    assert!(report["delta_to_search_ms"].as_u64().unwrap() <= 250);
    assert!(report["warm_speedup_x"].as_f64().unwrap() >= 10.0);
}

#[test]
fn move_burst_compaction_matches_fresh_hash() {
    let report = move_burst_report(50, 8);
    assert_eq!(report["content_hash_match"], true);
    assert_eq!(report["moved_bytes_match"], true);
}

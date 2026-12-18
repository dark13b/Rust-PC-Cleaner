//! Deterministic, synthetic full-corpus baseline. Never reads user files.
//! cargo run --locked --release --example search_bench -- 1000000 1000 5
use atlas_scanner::index::{IndexedEntry, VolumeIndex};
use serde_json::{json, Value};
use std::{collections::BinaryHeap, time::Instant};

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

fn percentiles(mut us: Vec<u128>) -> Value {
    us.sort_unstable();
    let at = |p: usize| us[(us.len() * p).div_ceil(100) - 1];
    json!({"p50_us":at(50),"p95_us":at(95),"p99_us":at(99)})
}

fn sample(queries: &[String], search: impl Fn(&str) -> Vec<usize>) -> Value {
    let mut digest = blake3::Hasher::new();
    let mut latencies = Vec::new();
    for query in queries {
        let start = Instant::now();
        let ids = search(query);
        latencies.push(start.elapsed().as_micros());
        digest.update(&(ids.len() as u64).to_le_bytes());
        for id in ids {
            digest.update(&(id as u64).to_le_bytes());
        }
    }
    json!({"latency":percentiles(latencies), "ordered_ids":digest.finalize().to_hex().to_string()})
}

fn folders(rows: Vec<Row>) -> Value {
    let volume = VolumeIndex {
        version: 1,
        volume_serial: 1,
        journal_id: 1,
        last_usn: 0,
        drive_root: "e:\\".into(),
        updated_at_unix: 0,
        entries: rows
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                let frn = i as u64 + 1;
                (
                    frn,
                    IndexedEntry {
                        frn,
                        parent_frn: 0,
                        name: row.name,
                        path: row.path,
                        is_dir: false,
                        attributes: 0,
                        allocated_size: 1,
                        mtime: 0,
                        ctime: 0,
                        in_recycle_bin: false,
                    },
                )
            })
            .collect(),
    };
    let mut times = vec![];
    for _ in 0..5 {
        let start = Instant::now();
        let (_, children) = volume.list_direct_children("e:\\work\\00000", 50);
        times.push(start.elapsed().as_micros());
        assert_eq!(children.len(), 50.min(volume.entries.len()));
    }
    percentiles(times)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut arg = |n| {
        args.next()
            .map(|s| s.parse::<usize>().expect("integer"))
            .unwrap_or(n)
    };
    let (n, count, rounds) = (arg(10000), arg(20), arg(2));
    assert!(n > 0 && count > 0 && rounds > 0);
    let rows = corpus(n);
    let queries = cases(count);
    std::hint::black_box(reference(&rows, &queries[0]));
    let runs: Vec<_> = (0..rounds)
        .map(|_| sample(&queries, |q| reference(&rows, q)))
        .collect();
    assert!(runs
        .iter()
        .all(|r| r["ordered_ids"] == runs[0]["ordered_ids"]));
    println!(
        "{}",
        json!({"fixture":"atlas-v1","rows":n,"queries":count,"linear":runs,"folder":folders(rows)})
    );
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

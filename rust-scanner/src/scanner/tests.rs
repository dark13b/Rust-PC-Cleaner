use super::fs_meta::to_wide;
use super::*;

fn sample_summary() -> ScanSummary {
    ScanSummary {
        generated_at: "2026-01-01T00:00:00Z".to_string(),
        data_dir: r"C:\ATLAS\data".to_string(),
        drives_scanned: 2,
        total_files: 125_430,
        total_dirs: 14_210,
        total_size_bytes: 536_870_912_000,
        total_size_gb: 500.0,
        total_capacity_gb: 1000.0,
        total_used_gb: 600.0,
        total_free_gb: 400.0,
        duplicate_groups_count: 18,
        duplicate_redundant_files: 42,
        duplicate_reclaimable_bytes: 4_831_838_208,
        duplicate_reclaimable_gb: 4.5,
        protected_pro_assets_count: 312,
        protected_pro_assets_gb: 28.75,
        recycle_bin_excluded_files: 9,
        inaccessible_folders: 3,
        inaccessible_notice: format_inaccessible_notice(3),
        elapsed_seconds: 6.4,
    }
}

#[test]
fn scan_summary_serializes_to_valid_json_roundtrip() {
    let summary = sample_summary();
    let json_str = summary.to_json_string().expect("serialize summary");
    let parsed: serde_json::Value = serde_json::from_str(&json_str).expect("must be valid JSON");
    assert_eq!(parsed["drives_scanned"], 2);
    assert_eq!(parsed["total_files"], 125_430);
    assert_eq!(parsed["duplicate_redundant_files"], 42);
    assert_eq!(parsed["duplicate_reclaimable_gb"], 4.5);
    assert_eq!(parsed["protected_pro_assets_count"], 312);
    assert_eq!(parsed["elapsed_seconds"], 6.4);

    let back: ScanSummary = serde_json::from_str(&json_str).expect("deserialize summary");
    assert_eq!(back, summary);
}

#[test]
fn scan_summary_formats_human_readable_table() {
    let table = sample_summary().format_summary_table();
    assert!(table.contains("ATLAS Storage Scan Summary"));
    assert!(table.contains("Drives Scanned"));
    assert!(table.contains("125430 files"));
    assert!(table.contains("500.000 GB"));
    assert!(table.contains("42 files in 18 groups"));
    assert!(table.contains("4.500 GB"));
    assert!(table.contains("312 files (28.750 GB)"));
    assert!(table.contains("6.4 s"));
}

#[test]
fn simulated_link_identity_counts_volumes_and_independent_copies() {
    let root = std::env::temp_dir().join(crate::journal::new_item_id());
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("package")).unwrap();
    for name in ["store", "package/link", "copy", "other_volume"] {
        fs::write(root.join(name), b"data").unwrap();
    }
    let (groups, skipped, total) =
        super::duplicates::scan_with_identity(&root, 1, |path| {
            match path.file_name().unwrap().to_str().unwrap() {
                "store" | "link" => Some((1, 7, 2)),
                "other_volume" => Some((2, 7, 2)),
                "copy" => Some((1, 9, 1)),
                _ => unreachable!(),
            }
        });
    assert_eq!((skipped, total), (1, 12));
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].len(), 3);
    assert!(groups[0].contains(&root.join("copy")));
    assert!(groups[0].contains(&root.join("other_volume")));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn hardlinked_files_are_deduplicated_and_not_reported_as_duplicates() {
    let root = std::env::temp_dir().join(format!("atlas_hardlink_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let payload = vec![0xABu8; 4096];
    let orig = root.join("orig.bin");
    let link1 = root.join("link1.bin");
    let link2 = root.join("link2.bin");
    fs::write(&orig, &payload).unwrap();
    fs::hard_link(&orig, &link1).unwrap();
    fs::hard_link(&orig, &link2).unwrap();

    // Hardlinks alone: 0 duplicate groups, 2 hardlinks deduplicated, bytes counted only once
    let (dups, hl_dedup, unique_bytes) = scan_dir_hardlinks_and_duplicates(&root, 1);
    assert!(
        dups.is_empty(),
        "Hardlinked files must NOT be reported as duplicates: {:?}",
        dups
    );
    assert_eq!(hl_dedup, 2);
    assert_eq!(unique_bytes, 4096);

    // Now add an independent copy with identical bytes -> must be reported as 1 duplicate group of 2 files
    let independent_copy = root.join("copy.bin");
    fs::write(&independent_copy, &payload).unwrap();
    let (dups2, hl_dedup2, unique_bytes2) = scan_dir_hardlinks_and_duplicates(&root, 1);
    assert_eq!(dups2.len(), 1);
    assert_eq!(dups2[0].len(), 2);
    assert_eq!(hl_dedup2, 2);
    assert_eq!(unique_bytes2, 8192);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn winsxs_pnpm_style_hardlink_tree_totals_are_deduplicated() {
    let root = std::env::temp_dir().join(format!("atlas_winsxs_hl_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let store = root.join("pnpm-store").join("v3");
    let pkg_a = root.join("app_a").join("node_modules").join("lodash");
    let pkg_b = root.join("app_b").join("node_modules").join("lodash");
    fs::create_dir_all(&store).unwrap();
    fs::create_dir_all(&pkg_a).unwrap();
    fs::create_dir_all(&pkg_b).unwrap();

    let payload = vec![0x5Au8; 8192];
    let canonical = store.join("index.js");
    fs::write(&canonical, &payload).unwrap();
    fs::hard_link(&canonical, pkg_a.join("index.js")).unwrap();
    fs::hard_link(&canonical, pkg_b.join("index.js")).unwrap();

    let (dups, hl_dedup, unique_bytes) = scan_dir_hardlinks_and_duplicates(&root, 1);
    assert!(dups.is_empty());
    assert_eq!(hl_dedup, 2);
    assert_eq!(unique_bytes, 8192);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn duplicate_and_similar_folders_merkle_detection() {
    let root = std::env::temp_dir().join(format!("atlas_merkle_dir_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    let dir_a = root.join("project_a");
    let dir_b = root.join("project_b_exact_copy");
    let dir_c = root.join("project_c_similar");
    let dir_d = root.join("project_d_different");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    fs::create_dir_all(&dir_c).unwrap();
    fs::create_dir_all(&dir_d).unwrap();

    // Exact duplicates: dir_a and dir_b share all 4 files identically
    for i in 0..4 {
        let content = format!("shared-payload-file-{}", i);
        fs::write(dir_a.join(format!("f{}.txt", i)), &content).unwrap();
        fs::write(dir_b.join(format!("f{}.txt", i)), &content).unwrap();
    }

    // Similar folder: dir_c shares 3 of 4 files with dir_a (Jaccard = 3 / 5 = 0.60, or 3 of 4 = 0.75 with 3 files)
    for i in 0..3 {
        let content = format!("shared-payload-file-{}", i);
        fs::write(dir_c.join(format!("f{}.txt", i)), &content).unwrap();
    }
    // dir_c has 3/4 = 0.75 Jaccard overlap with dir_a & dir_b

    // Completely different folder
    fs::write(dir_d.join("unique.txt"), "completely-unrelated").unwrap();

    let report = find_duplicate_and_similar_folders(&root, 0.70, 2);
    assert_eq!(
        report.duplicate_folders.len(),
        1,
        "expected exactly 1 identical duplicate folder group: {:?}",
        report.duplicate_folders
    );
    assert_eq!(report.duplicate_folders[0].folders.len(), 2);
    assert_eq!(report.duplicate_folders[0].file_count, 4);

    assert!(
        !report.similar_folders.is_empty(),
        "expected similar folder pairs >= 70% overlap"
    );
    assert!(report
        .similar_folders
        .iter()
        .any(|p| p.similarity >= 0.70 && p.shared_files == 3));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cloud_placeholder_files_are_never_opened() {
    let root = std::env::temp_dir().join(format!("atlas_cloud_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let placeholder = root.join("onedrive_stub.bin");
    fs::write(&placeholder, b"stub-bytes").unwrap();

    // 1. Assert RECALL_ON_OPEN and RECALL_ON_DATA_ACCESS never invoke the file-open callback
    let mut open_calls = 0usize;
    for flag in [
        FILE_ATTRIBUTE_RECALL_ON_OPEN,
        FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_OFFLINE,
    ] {
        let opened = inspect_file_for_scan(&placeholder, flag, |_| {
            open_calls += 1;
            Ok(())
        })
        .unwrap();
        assert!(!opened, "placeholder with flag {:#x} must be skipped", flag);
    }
    assert_eq!(
        open_calls, 0,
        "cloud placeholder files must NEVER be opened"
    );

    // Normal file IS opened
    let opened_normal = inspect_file_for_scan(&placeholder, 0x20, |_| {
        open_calls += 1;
        Ok(())
    })
    .unwrap();
    assert!(opened_normal);
    assert_eq!(open_calls, 1);

    // 2. Real Win32 FILE_ATTRIBUTE_OFFLINE on temp file is skipped by directory scanner
    let wide = to_wide(placeholder.as_os_str());
    let set_ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(
            wide.as_ptr(),
            FILE_ATTRIBUTE_OFFLINE,
        )
    };
    assert_ne!(set_ok, 0, "SetFileAttributesW(OFFLINE) should succeed");

    let normal_file = root.join("local.bin");
    fs::write(&normal_file, vec![1u8; 1024]).unwrap();

    let (_dups, _hl, unique_bytes) = scan_dir_hardlinks_and_duplicates(&root, 1);
    assert_eq!(
        unique_bytes, 1024,
        "offline cloud placeholder must be excluded from scan totals"
    );

    let _ =
        unsafe { windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(wide.as_ptr(), 0x20) };
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn inaccessible_folders_notice_is_explicit() {
    assert_eq!(format_inaccessible_notice(0), None);
    assert_eq!(
        format_inaccessible_notice(7),
        Some("7 folders inaccessible (other user profiles)".to_string())
    );
    let table = sample_summary().format_summary_table();
    assert!(table.contains("3 folders inaccessible (other user profiles)"));
}

#[test]
fn benchmark_drive_runs_on_temp_dir_without_requiring_elevation() {
    let root = std::env::temp_dir().join(format!("atlas_bench_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    for i in 0..5 {
        fs::write(root.join(format!("file_{}.txt", i)), b"hello").unwrap();
    }

    let report = benchmark_drive(&root.to_string_lossy());
    assert_eq!(report.rayon.status, "ok");
    assert_eq!(report.rayon.files, 5);
    assert_eq!(report.mft.status, "skipped (MFT requires a drive root)");
    assert_eq!(report.mft.files, 0);
    assert!(report.rayon.files_per_sec > 0.0);
    let formatted = report.format_report();
    assert!(formatted.contains("ATLAS Scanner Benchmark"));
    assert!(formatted.contains("[rayon]"));
    assert!(formatted.contains("[mft]"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn folder_dups_fails_closed_when_directory_contains_skipped_git_or_cloud_entries() {
    let root = std::env::temp_dir().join(format!(
        "atlas_merkle_fail_closed_{}",
        crate::journal::new_item_id()
    ));
    let dir_a = root.join("folder_with_git");
    let dir_b = root.join("folder_without_git");
    fs::create_dir_all(dir_a.join(".git")).unwrap();
    fs::create_dir_all(&dir_b).unwrap();

    for i in 0..3 {
        let body = format!("shared-content-{i}");
        fs::write(dir_a.join(format!("f{i}.txt")), &body).unwrap();
        fs::write(dir_b.join(format!("f{i}.txt")), &body).unwrap();
    }
    fs::write(dir_a.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();

    // Folder A contains `.git` (unverified/skipped) -> MUST NOT match Folder B as an exact duplicate!
    let report = find_duplicate_and_similar_folders(&root, 0.70, 2);
    assert!(
        report.duplicate_folders.is_empty(),
        "Folder containing .git must never match folder without .git: {:?}",
        report.duplicate_folders
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn non_unreal_saved_and_intermediate_folders_are_not_flagged_as_project_caches() {
    let root = std::env::temp_dir().join(format!(
        "atlas_pro_cache_fp_{}",
        crate::journal::new_item_id()
    ));
    let photos_saved = root.join("Photos").join("Saved");
    let courses_intermediate = root.join("Courses").join("Intermediate");
    let unreal_proj = root.join("MyGame");
    let unreal_intermediate = unreal_proj.join("Intermediate");
    fs::create_dir_all(&photos_saved).unwrap();
    fs::create_dir_all(&courses_intermediate).unwrap();
    fs::create_dir_all(&unreal_intermediate).unwrap();

    fs::write(photos_saved.join("family.jpg"), vec![1u8; 4096]).unwrap();
    fs::write(courses_intermediate.join("lesson1.pdf"), vec![2u8; 4096]).unwrap();
    fs::write(unreal_proj.join("MyGame.uproject"), "{}").unwrap();
    fs::write(unreal_intermediate.join("shader.bin"), vec![3u8; 4096]).unwrap();

    let total_files = AtomicU64::new(0);
    let total_dirs = AtomicU64::new(0);
    let total_alloc_bytes = AtomicU64::new(0);
    let d_files = AtomicU64::new(0);
    let d_dirs = AtomicU64::new(0);
    let d_bytes = AtomicU64::new(0);
    let d_inacc = AtomicUsize::new(0);
    let cloud_skipped = AtomicU64::new(0);
    let reparse_skipped = AtomicU64::new(0);
    let hardlinks_deduplicated = AtomicU64::new(0);
    let seen_hardlinks = DashMap::new();
    let recycle_bin_bytes = AtomicU64::new(0);
    let recycle_bin_files = AtomicU64::new(0);
    let inaccessible_count = AtomicUsize::new(0);
    let inaccessible_sample = Mutex::new(Vec::new());
    let cat_stats = DashMap::new();
    let ext_stats = DashMap::new();
    let special_stats = DashMap::new();
    let folder_bytes = DashMap::new();
    let folder_files = DashMap::new();
    let folder_children = DashMap::new();
    let large_files = Mutex::new(Vec::new());
    let dup_candidates = DashMap::new();
    let age_buckets = DashMap::new();
    let forgotten_files = Mutex::new(Vec::new());
    let pro_assets = DashMap::new();
    let pro_caches = DashMap::new();
    let temp_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let dump_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let installer_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let incomplete_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let large_log_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let old_arch_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let empty_dirs_count = AtomicU64::new(0);

    let ctx = WalkCtx {
        now_unix: 1_750_000_000,
        d_files: &d_files,
        d_dirs: &d_dirs,
        d_bytes: &d_bytes,
        d_inacc: &d_inacc,
        total_files: &total_files,
        total_dirs: &total_dirs,
        total_alloc_bytes: &total_alloc_bytes,
        cloud_skipped: &cloud_skipped,
        reparse_skipped: &reparse_skipped,
        hardlinks_deduplicated: &hardlinks_deduplicated,
        seen_hardlinks: &seen_hardlinks,
        recycle_bin_bytes: &recycle_bin_bytes,
        recycle_bin_files: &recycle_bin_files,
        inaccessible_count: &inaccessible_count,
        inaccessible_sample: &inaccessible_sample,
        cat_stats: &cat_stats,
        ext_stats: &ext_stats,
        special_stats: &special_stats,
        folder_bytes: &folder_bytes,
        folder_files: &folder_files,
        folder_children: &folder_children,
        large_files: &large_files,
        dup_candidates: &dup_candidates,
        age_buckets: &age_buckets,
        forgotten_files: &forgotten_files,
        pro_assets: &pro_assets,
        pro_caches: &pro_caches,
        temp_stats: &temp_stats,
        dump_stats: &dump_stats,
        installer_stats: &installer_stats,
        incomplete_stats: &incomplete_stats,
        large_log_stats: &large_log_stats,
        old_arch_stats: &old_arch_stats,
        empty_dirs_count: &empty_dirs_count,
        cancel: None,
    };

    walk_dir(root.clone(), 0, None, &ctx);

    assert!(
        !pro_caches.contains_key(&photos_saved.to_string_lossy().to_string()),
        "Photos\\Saved without .uproject must NOT be flagged as project cache"
    );
    assert!(
        !pro_caches.contains_key(&courses_intermediate.to_string_lossy().to_string()),
        "Courses\\Intermediate without .uproject must NOT be flagged as project cache"
    );
    assert!(
        pro_caches.contains_key(&unreal_intermediate.to_string_lossy().to_string()),
        "Unreal MyGame\\Intermediate WITH sibling .uproject SHOULD be flagged as project cache"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn win32_long_path_handles_drive_unc_short_and_prefixed_paths() {
    use super::fs_meta::win32_long_path;

    let short = Path::new(r"C:\short\file.txt");
    assert_eq!(win32_long_path(short), short);

    let long_seg = "a".repeat(130);
    let long_drive = PathBuf::from(format!(r"C:\{}\{}", long_seg, long_seg));
    assert!(long_drive.to_string_lossy().len() >= 260);
    assert_eq!(
        win32_long_path(&long_drive),
        PathBuf::from(format!(r"\\?\C:\{}\{}", long_seg, long_seg))
    );

    let long_forward = PathBuf::from(format!("C:/{}/{}", long_seg, long_seg));
    assert_eq!(
        win32_long_path(&long_forward),
        PathBuf::from(format!(r"\\?\C:\{}\{}", long_seg, long_seg))
    );

    let long_unc = PathBuf::from(format!(r"\\server\share\{}\{}", long_seg, long_seg));
    assert_eq!(
        win32_long_path(&long_unc),
        PathBuf::from(format!(r"\\?\UNC\server\share\{}\{}", long_seg, long_seg))
    );

    let already_prefixed = PathBuf::from(format!(r"\\?\C:\{}\{}", long_seg, long_seg));
    assert_eq!(win32_long_path(&already_prefixed), already_prefixed);

    let relative = PathBuf::from(format!(r"rel\{}\{}", long_seg, long_seg));
    assert_eq!(win32_long_path(&relative), relative);
}

#[test]
fn long_path_over_260_chars_walk_and_metadata_succeed() {
    use super::fs_meta::{allocated_file_size, win32_long_path};

    let root =
        std::env::temp_dir().join(format!("atlas_longpath_{}", crate::journal::new_item_id()));
    let mut deep_dir = root.clone();
    for i in 0..8 {
        deep_dir = deep_dir.join(format!("segment_{:02}_{}", i, "x".repeat(32)));
    }
    let long_file = deep_dir.join("payload_long_filename.bin");
    assert!(
        long_file.to_string_lossy().len() > 270,
        "Test path must exceed 260 chars, got {}",
        long_file.to_string_lossy().len()
    );

    fs::create_dir_all(win32_long_path(&deep_dir)).expect("create long nested dir");
    let payload = vec![0x42u8; 70_000];
    fs::write(win32_long_path(&long_file), &payload).expect("write long file");

    // 1. Win32 metadata helpers succeed on >260-char paths
    assert!(
        query_hardlink_identity(&long_file).is_some(),
        "query_hardlink_identity must succeed on >260-char path"
    );
    let alloc = allocated_file_size(&long_file, payload.len() as u64);
    assert!(alloc <= payload.len() as u64 && alloc > 0);

    // 2. Recursive `walk_dir` traverses >260-char directories without inaccessible errors
    let total_files = AtomicU64::new(0);
    let total_dirs = AtomicU64::new(0);
    let total_alloc_bytes = AtomicU64::new(0);
    let d_files = AtomicU64::new(0);
    let d_dirs = AtomicU64::new(0);
    let d_bytes = AtomicU64::new(0);
    let d_inacc = AtomicUsize::new(0);
    let cloud_skipped = AtomicU64::new(0);
    let reparse_skipped = AtomicU64::new(0);
    let hardlinks_deduplicated = AtomicU64::new(0);
    let seen_hardlinks = DashMap::new();
    let recycle_bin_bytes = AtomicU64::new(0);
    let recycle_bin_files = AtomicU64::new(0);
    let inaccessible_count = AtomicUsize::new(0);
    let inaccessible_sample = Mutex::new(Vec::new());
    let cat_stats = DashMap::new();
    let ext_stats = DashMap::new();
    let special_stats = DashMap::new();
    let folder_bytes = DashMap::new();
    let folder_files = DashMap::new();
    let folder_children = DashMap::new();
    let large_files = Mutex::new(Vec::new());
    let dup_candidates = DashMap::new();
    let age_buckets = DashMap::new();
    let forgotten_files = Mutex::new(Vec::new());
    let pro_assets = DashMap::new();
    let pro_caches = DashMap::new();
    let temp_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let dump_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let installer_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let incomplete_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let large_log_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let old_arch_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let empty_dirs_count = AtomicU64::new(0);

    let ctx = WalkCtx {
        now_unix: 1_750_000_000,
        d_files: &d_files,
        d_dirs: &d_dirs,
        d_bytes: &d_bytes,
        d_inacc: &d_inacc,
        total_files: &total_files,
        total_dirs: &total_dirs,
        total_alloc_bytes: &total_alloc_bytes,
        cloud_skipped: &cloud_skipped,
        reparse_skipped: &reparse_skipped,
        hardlinks_deduplicated: &hardlinks_deduplicated,
        seen_hardlinks: &seen_hardlinks,
        recycle_bin_bytes: &recycle_bin_bytes,
        recycle_bin_files: &recycle_bin_files,
        inaccessible_count: &inaccessible_count,
        inaccessible_sample: &inaccessible_sample,
        cat_stats: &cat_stats,
        ext_stats: &ext_stats,
        special_stats: &special_stats,
        folder_bytes: &folder_bytes,
        folder_files: &folder_files,
        folder_children: &folder_children,
        large_files: &large_files,
        dup_candidates: &dup_candidates,
        age_buckets: &age_buckets,
        forgotten_files: &forgotten_files,
        pro_assets: &pro_assets,
        pro_caches: &pro_caches,
        temp_stats: &temp_stats,
        dump_stats: &dump_stats,
        installer_stats: &installer_stats,
        incomplete_stats: &incomplete_stats,
        large_log_stats: &large_log_stats,
        old_arch_stats: &old_arch_stats,
        empty_dirs_count: &empty_dirs_count,
        cancel: None,
    };

    walk_dir(root.clone(), 0, None, &ctx);
    assert_eq!(d_inacc.load(Ordering::Relaxed), 0);
    assert_eq!(total_files.load(Ordering::Relaxed), 1);
    assert_eq!(total_alloc_bytes.load(Ordering::Relaxed), alloc);
    assert!(
        folder_bytes.contains_key(&root.to_string_lossy().to_string()),
        "Ancestor rollup keys must stay normalized without \\\\?\\ prefix"
    );

    // 3. Duplicate scanning also succeeds on >260-char files
    let long_copy = deep_dir.join("payload_long_filename_copy.bin");
    fs::write(win32_long_path(&long_copy), &payload).expect("write long copy");
    let (dups, _, _) = scan_dir_hardlinks_and_duplicates(&root, 1);
    assert_eq!(dups.len(), 1);
    assert_eq!(dups[0].len(), 2);

    // Clean up nested long directories bottom-up via extended-length paths
    let _ = fs::remove_file(win32_long_path(&long_file));
    let _ = fs::remove_file(win32_long_path(&long_copy));
    let mut cur = deep_dir.as_path();
    while cur != root {
        let _ = fs::remove_dir(win32_long_path(cur));
        match cur.parent() {
            Some(p) => cur = p,
            None => break,
        }
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn storage_scan_cancellation_aborts_promptly_without_overwriting_storage_json() {
    let base = std::env::temp_dir().join(format!(
        "atlas_scan_cancel_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    let data_dir = base.join("data");
    let sample_dir = base.join("sample");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&sample_dir).unwrap();

    // 1. Pre-existing storage.json sentinel must NOT be overwritten when cancelled
    let sentinel = serde_json::json!({"sentinel": "keep_me_intact"});
    let storage_json_path = data_dir.join("storage.json");
    atomic_write_json(&storage_json_path, &sentinel).unwrap();

    let cancel = Arc::new(AtomicBool::new(true));
    let err = run_storage_scan_with_cancel(&data_dir, Some(Arc::clone(&cancel)), |_| {})
        .expect_err("Cancelled storage scan must return Err");
    assert!(
        err.to_lowercase().contains("cancel"),
        "expected cancellation error, got: {err}"
    );
    let after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&storage_json_path).unwrap()).unwrap();
    assert_eq!(
        after, sentinel,
        "Cancelled scan must NOT overwrite existing storage.json"
    );

    // 2. walk_dir with cancel=true must exit immediately without counting files
    fs::write(sample_dir.join("a.bin"), vec![1u8; 4096]).unwrap();
    fs::write(sample_dir.join("b.bin"), vec![1u8; 4096]).unwrap();

    let d_files = AtomicU64::new(0);
    let d_dirs = AtomicU64::new(0);
    let d_bytes = AtomicU64::new(0);
    let d_inacc = AtomicUsize::new(0);
    let total_files = AtomicU64::new(0);
    let total_dirs = AtomicU64::new(0);
    let total_alloc_bytes = AtomicU64::new(0);
    let cloud_skipped = AtomicU64::new(0);
    let reparse_skipped = AtomicU64::new(0);
    let hardlinks_deduplicated = AtomicU64::new(0);
    let seen_hardlinks: DashMap<(u32, u128), ()> = DashMap::new();
    let recycle_bin_bytes = AtomicU64::new(0);
    let recycle_bin_files = AtomicU64::new(0);
    let inaccessible_count = AtomicUsize::new(0);
    let inaccessible_sample: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let cat_stats: DashMap<&'static str, (u64, u64)> = DashMap::new();
    let ext_stats: DashMap<String, (u64, u64)> = DashMap::new();
    let special_stats: DashMap<&'static str, (u64, u64)> = DashMap::new();
    let folder_bytes: DashMap<String, u64> = DashMap::new();
    let folder_files: DashMap<String, u64> = DashMap::new();
    let folder_children: DashMap<String, Mutex<HashSet<String>>> = DashMap::new();
    let large_files: Mutex<Vec<FileEntryRec>> = Mutex::new(Vec::new());
    let dup_candidates: DupCandidatesMap = DashMap::new();
    let age_buckets: DashMap<&'static str, (u64, u64)> = DashMap::new();
    let forgotten_files: Mutex<Vec<ForgottenFileEntry>> = Mutex::new(Vec::new());
    let pro_assets: ProAssetsMap = DashMap::new();
    let pro_caches: DashMap<String, (String, u64)> = DashMap::new();
    let temp_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let dump_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let installer_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let incomplete_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let large_log_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let old_arch_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let empty_dirs_count = AtomicU64::new(0);

    let ctx = WalkCtx {
        now_unix: 1_750_000_000,
        d_files: &d_files,
        d_dirs: &d_dirs,
        d_bytes: &d_bytes,
        d_inacc: &d_inacc,
        total_files: &total_files,
        total_dirs: &total_dirs,
        total_alloc_bytes: &total_alloc_bytes,
        cloud_skipped: &cloud_skipped,
        reparse_skipped: &reparse_skipped,
        hardlinks_deduplicated: &hardlinks_deduplicated,
        seen_hardlinks: &seen_hardlinks,
        recycle_bin_bytes: &recycle_bin_bytes,
        recycle_bin_files: &recycle_bin_files,
        inaccessible_count: &inaccessible_count,
        inaccessible_sample: &inaccessible_sample,
        cat_stats: &cat_stats,
        ext_stats: &ext_stats,
        special_stats: &special_stats,
        folder_bytes: &folder_bytes,
        folder_files: &folder_files,
        folder_children: &folder_children,
        large_files: &large_files,
        dup_candidates: &dup_candidates,
        age_buckets: &age_buckets,
        forgotten_files: &forgotten_files,
        pro_assets: &pro_assets,
        pro_caches: &pro_caches,
        temp_stats: &temp_stats,
        dump_stats: &dump_stats,
        installer_stats: &installer_stats,
        incomplete_stats: &incomplete_stats,
        large_log_stats: &large_log_stats,
        old_arch_stats: &old_arch_stats,
        empty_dirs_count: &empty_dirs_count,
        cancel: Some(&cancel),
    };
    walk_dir(sample_dir.clone(), 0, None, &ctx);
    assert_eq!(total_files.load(Ordering::Relaxed), 0);

    // 3. verify_exact_duplicates with cancel=true must return empty immediately
    dup_candidates.insert(
        4096,
        Mutex::new(vec![
            duplicates::DupCandidateEntry::from_path_times(
                sample_dir.join("a.bin").to_string_lossy().to_string(),
                1,
                1,
            ),
            duplicates::DupCandidateEntry::from_path_times(
                sample_dir.join("b.bin").to_string_lossy().to_string(),
                1,
                1,
            ),
        ]),
    );
    let (dups, rec_bytes, dup_files) =
        verify_exact_duplicates(dup_candidates, Some(&cancel), &|_| {});
    assert!(dups.is_empty());
    assert_eq!(rec_bytes, 0);
    assert_eq!(dup_files, 0);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn fast_dir_enumerator_and_single_handle_hardlink_alloc_match_expected_semantics() {
    use super::fs_meta::{query_hardlink_and_allocated, read_dir_fast};

    let root = std::env::temp_dir().join(format!(
        "atlas_fast_walk_test_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    let sub = root.join("empty_sub");
    fs::create_dir_all(&sub).unwrap();

    let payload = vec![0x77u8; 300_000];
    let f1 = root.join("orig.bin");
    let f2 = root.join("link.bin");
    let f3 = root.join("copy.bin");
    fs::write(&f1, &payload).unwrap();
    fs::hard_link(&f1, &f2).unwrap();
    fs::write(&f3, &payload).unwrap();

    let (entries, partial_root) = read_dir_fast(&root).expect("read_dir_fast root");
    assert!(partial_root.is_none());
    assert_eq!(entries.len(), 4);
    let (sub_entries, partial_sub) = read_dir_fast(&sub).expect("read_dir_fast empty_sub");
    assert!(partial_sub.is_none());
    assert!(sub_entries.is_empty());

    let (vs1, fi1, n1, alloc1) =
        query_hardlink_and_allocated(&f1, true, payload.len() as u64).expect("f1 handle");
    let (vs2, fi2, n2, _) =
        query_hardlink_and_allocated(&f2, false, payload.len() as u64).expect("f2 handle");
    assert_eq!((vs1, fi1), (vs2, fi2));
    assert!(n1 >= 2 && n2 >= 2);
    assert!(alloc1 > 0 && alloc1 <= payload.len() as u64);

    // Verify duplicate verifier deduplicates hardlinks up-front while keeping real copy.
    let dup_candidates: DupCandidatesMap = DashMap::new();
    dup_candidates.insert(
        payload.len() as u64,
        Mutex::new(vec![
            duplicates::DupCandidateEntry::from_path_times(
                f1.to_string_lossy().to_string(),
                100,
                100,
            ),
            duplicates::DupCandidateEntry::from_path_times(
                f2.to_string_lossy().to_string(),
                100,
                100,
            ),
            duplicates::DupCandidateEntry::from_path_times(
                f3.to_string_lossy().to_string(),
                100,
                100,
            ),
        ]),
    );
    let (groups, rec_bytes, dup_files) = verify_exact_duplicates(dup_candidates, None, &|_| {});
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["copies"], 2);
    assert_eq!(dup_files, 1);
    assert_eq!(rec_bytes, payload.len() as u64);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn folder_dups_reuses_hash_cache_prunes_overlapping_roots_and_honors_cancel() {
    let root = std::env::temp_dir().join(format!(
        "atlas_b02_merkle_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    let a = root.join("copy_a");
    let b = root.join("copy_b");
    fs::create_dir_all(a.join("sub")).unwrap();
    fs::create_dir_all(b.join("sub")).unwrap();
    fs::write(a.join("sub").join("one.bin"), vec![0x11u8; 4096]).unwrap();
    fs::write(a.join("sub").join("two.bin"), vec![0x22u8; 4096]).unwrap();
    fs::write(b.join("sub").join("one.bin"), vec![0x11u8; 4096]).unwrap();
    fs::write(b.join("sub").join("two.bin"), vec![0x22u8; 4096]).unwrap();

    let fb = DashMap::new();
    let ff = DashMap::new();
    for p in [&a, &b, &a.join("sub"), &b.join("sub")] {
        fb.insert(p.to_string_lossy().to_string(), 8192);
        ff.insert(p.to_string_lossy().to_string(), 2);
    }

    let cache = std::sync::RwLock::new(super::hash_cache::HashCache::default());
    let cancel = AtomicBool::new(false);
    let groups = find_duplicate_folders_from_stats_with_options(
        &fb,
        &ff,
        1024,
        2,
        50,
        Some(&cancel),
        Some(&cache),
    );
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].folders.len(), 2);
    assert!(!cache.read().unwrap().is_empty());

    // Cancellation stops folder duplicate verification immediately.
    cancel.store(true, Ordering::Release);
    let cancelled_groups = find_duplicate_folders_from_stats_with_options(
        &fb,
        &ff,
        1024,
        2,
        50,
        Some(&cancel),
        Some(&cache),
    );
    assert!(cancelled_groups.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn bulk_dir_ids_match_handle_identity_and_mtime_ns() {
    use super::fs_meta::read_dir_fast_with_ids;

    let root = std::env::temp_dir().join(format!(
        "atlas_bulk_id_test_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    fs::create_dir_all(&root).unwrap();
    let orig = root.join("orig.bin");
    let link = root.join("hardlink.bin");
    let other = root.join("other.bin");
    fs::write(&orig, vec![0x33u8; 16_384]).unwrap();
    fs::hard_link(&orig, &link).unwrap();
    fs::write(&other, vec![0x44u8; 4_096]).unwrap();

    let (entries, partial) = read_dir_fast_with_ids(&root, false).expect("bulk dir info");
    assert!(partial.is_none());
    assert_eq!(entries.len(), 3);

    for e in &entries {
        let p = root.join(&e.file_name);
        let (_, handle_fid, _) = query_hardlink_identity(&p).expect("handle identity");
        assert_ne!(
            e.file_id_128, 0,
            "NTFS bulk enumeration must return non-zero 128-bit FileId"
        );
        assert_eq!(
            e.file_id_128,
            u128::from(handle_fid),
            "Bulk FileId must match BY_HANDLE_FILE_INFORMATION"
        );
        let meta = fs::symlink_metadata(&p).unwrap();
        assert_eq!(e.size, meta.len(), "EndOfFile logical size must match metadata len");
        let std_ns = meta
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        assert_eq!(e.mtime_ns, std_ns, "100-ns FILETIME conversion must match std Metadata");
    }

    let orig_id = entries
        .iter()
        .find(|e| e.file_name == "orig.bin")
        .unwrap()
        .file_id_128;
    let link_id = entries
        .iter()
        .find(|e| e.file_name == "hardlink.bin")
        .unwrap()
        .file_id_128;
    let other_id = entries
        .iter()
        .find(|e| e.file_name == "other.bin")
        .unwrap()
        .file_id_128;
    assert_eq!(orig_id, link_id);
    assert_ne!(orig_id, other_id);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn four_kb_head_tail_collision_is_rejected_and_warm_cache_invalidates_on_middle_byte_edit() {
    use super::duplicates::{verify_exact_duplicates_with_cache, DupCandidateEntry};

    let root = std::env::temp_dir().join(format!(
        "atlas_4k_collision_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    let cache_dir = root.join("cache");
    let files_dir = root.join("files");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::create_dir_all(&files_dir).unwrap();

    // 512 KiB files sharing identical 4 KiB head and 4 KiB tail, differing by 1 byte at offset 200 KiB.
    let mut buf_a = vec![0xA5u8; 512 * 1024];
    for (i, b) in buf_a.iter_mut().enumerate() {
        *b = ((i * 31 + 7) & 0xFF) as u8;
    }
    let mut buf_b = buf_a.clone();
    buf_b[200 * 1024] ^= 0x01;

    let fa = files_dir.join("a.bin");
    let fb = files_dir.join("b_mid_diff.bin");
    let fc = files_dir.join("c_exact_copy_of_a.bin");
    fs::write(&fa, &buf_a).unwrap();
    fs::write(&fb, &buf_b).unwrap();
    fs::write(&fc, &buf_a).unwrap();

    let make_map = || {
        let m: DupCandidatesMap = DashMap::new();
        m.insert(
            buf_a.len() as u64,
            Mutex::new(vec![
                DupCandidateEntry::from_path_times(fa.to_string_lossy().to_string(), 10, 10),
                DupCandidateEntry::from_path_times(fb.to_string_lossy().to_string(), 10, 10),
                DupCandidateEntry::from_path_times(fc.to_string_lossy().to_string(), 10, 10),
            ]),
        );
        m
    };

    // Cold run: `fa` and `fc` match, `fb` (4KB head+tail collision!) MUST be rejected by full BLAKE3!
    let (cold_groups, cold_rec, cold_files) =
        verify_exact_duplicates_with_cache(make_map(), None, Some(&cache_dir), &|_| {});
    assert_eq!(cold_groups.len(), 1);
    assert_eq!(cold_groups[0]["copies"], 2);
    assert_eq!(cold_files, 1);
    assert_eq!(cold_rec, buf_a.len() as u64);

    // Warm run: must produce the exact same verified result from persistent caches.
    let (warm_groups, warm_rec, warm_files) =
        verify_exact_duplicates_with_cache(make_map(), None, Some(&cache_dir), &|_| {});
    assert_eq!(warm_groups.len(), 1);
    assert_eq!(warm_groups[0]["copies"], 2);
    assert_eq!(warm_files, 1);
    assert_eq!(warm_rec, buf_a.len() as u64);

    // Mutate 1 middle byte of `fc` (same size!) -> warm cache MUST invalidate and report 0 duplicates.
    let mut buf_c_mut = buf_a.clone();
    buf_c_mut[250 * 1024] ^= 0x80;
    std::thread::sleep(std::time::Duration::from_millis(15));
    fs::write(&fc, &buf_c_mut).unwrap();

    let (mut_groups, mut_rec, mut_files) =
        verify_exact_duplicates_with_cache(make_map(), None, Some(&cache_dir), &|_| {});
    assert!(mut_groups.is_empty(), "mutated file must invalidate warm cache");
    assert_eq!(mut_rec, 0);
    assert_eq!(mut_files, 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn two_stage_merkle_with_incomplete_parent_still_emits_duplicate_child_subtrees() {
    let root = std::env::temp_dir().join(format!(
        "atlas_2stage_merkle_child_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    let parent_a = root.join("parent_a");
    let parent_b = root.join("parent_b");
    let child_a = parent_a.join("shared_child");
    let child_b = parent_b.join("shared_child");
    fs::create_dir_all(parent_a.join(".git")).unwrap();
    fs::create_dir_all(&child_a).unwrap();
    fs::create_dir_all(&child_b).unwrap();

    fs::write(parent_a.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(parent_b.join("extra.txt"), vec![0x99u8; 2048]).unwrap();
    for name in ["f1.bin", "f2.bin"] {
        let data = format!("identical-child-payload-{name}").into_bytes();
        fs::write(child_a.join(name), &data).unwrap();
        fs::write(child_b.join(name), &data).unwrap();
    }

    let child_sz: u64 = ["f1.bin", "f2.bin"]
        .iter()
        .map(|n| fs::metadata(child_a.join(n)).unwrap().len())
        .sum();

    let fb = DashMap::new();
    let ff = DashMap::new();
    // Both parents and both children enter candidate buckets (`prune_overlapping_roots` keeps only
    // `parent_a` and `parent_b` as top roots, where `parent_a` is incomplete due to `.git`!).
    fb.insert(parent_a.to_string_lossy().to_string(), child_sz + 2048);
    ff.insert(parent_a.to_string_lossy().to_string(), 3);
    fb.insert(parent_b.to_string_lossy().to_string(), child_sz + 2048);
    ff.insert(parent_b.to_string_lossy().to_string(), 3);
    fb.insert(child_a.to_string_lossy().to_string(), child_sz);
    ff.insert(child_a.to_string_lossy().to_string(), 2);
    fb.insert(child_b.to_string_lossy().to_string(), child_sz);
    ff.insert(child_b.to_string_lossy().to_string(), 2);

    let cache = std::sync::RwLock::new(super::hash_cache::HashCache::default());
    let groups =
        find_duplicate_folders_from_stats_with_options(&fb, &ff, 16, 2, 50, None, Some(&cache));
    assert_eq!(groups.len(), 1, "child subtrees must still be emitted and matched");
    assert_eq!(groups[0].folders.len(), 2);
    assert_eq!(groups[0].total_bytes, child_sz);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn duplicate_verifier_rejects_offline_cloud_placeholder_candidates_without_recall() {
    use super::duplicates::{verify_exact_duplicates, DupCandidateEntry};

    let root = std::env::temp_dir().join(format!(
        "atlas_dup_cloud_safe_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    fs::create_dir_all(&root).unwrap();
    let local_file = root.join("local.bin");
    let cloud_stub = root.join("cloud_stub.bin");
    let payload = vec![0x5Cu8; 32_768];
    fs::write(&local_file, &payload).unwrap();
    fs::write(&cloud_stub, &payload).unwrap();

    let wide = to_wide(cloud_stub.as_os_str());
    let set_ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(
            wide.as_ptr(),
            FILE_ATTRIBUTE_OFFLINE,
        )
    };
    assert_ne!(set_ok, 0);

    let m: DupCandidatesMap = DashMap::new();
    m.insert(
        payload.len() as u64,
        Mutex::new(vec![
            DupCandidateEntry::from_path_times(local_file.to_string_lossy().to_string(), 1, 1),
            DupCandidateEntry::from_path_times(cloud_stub.to_string_lossy().to_string(), 1, 1),
        ]),
    );
    let (groups, rec, cnt) = verify_exact_duplicates(m, None, &|_| {});
    assert!(
        groups.is_empty(),
        "offline cloud placeholder must be rejected pre-open and never matched"
    );
    assert_eq!(rec, 0);
    assert_eq!(cnt, 0);

    let _ =
        unsafe { windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(wide.as_ptr(), 0x20) };
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn b05_parse_extd_dir_info_handles_exact_65536_boundary_and_rejects_malformed_records() {
    use super::fs_meta::parse_file_id_extd_dir_info_buffer;

    // 1. Place an 88-byte header + 4-byte UTF-16 filename ("ab") right at offset 65444..65536!
    // Old 96-byte `read_unaligned::<FILE_ID_EXTD_DIR_INFO>` would overread 4 bytes past 65536 (UB).
    let mut buf = vec![0u8; 65536];
    let last_off: usize = 65536 - 92; // 65444 (Wait: 65444 % 8 == 4! Use 65536 - 96 + 8 = 65448 -> 65448 + 88 = 65536, so 65440 + 88 + 8 = 65536 -> off = 65440, name = 8 bytes -> 65528, or buf len = 65532 with off = 65440, name = 4 bytes -> exact end 65532!)
    let _ = last_off;

    // Exact buffer end with 4-byte filename (`88 + 4 = 92` bytes remaining at `off = 65440` in a `65532`-byte slice)
    buf.resize(65532, 0);
    // Entry 0 at off=0 -> NextEntryOffset = 65440, name = "first" (10 bytes)
    buf[0..4].copy_from_slice(&(65440u32).to_le_bytes());
    buf[40..48].copy_from_slice(&(1234i64).to_le_bytes()); // EndOfFile
    buf[56..60].copy_from_slice(&(0x20u32).to_le_bytes()); // ARCHIVE
    buf[60..64].copy_from_slice(&(10u32).to_le_bytes()); // FileNameLength = 10
    buf[72..88].copy_from_slice(&(0x0102_0304_0506_0708_u128).to_le_bytes());
    for (i, ch) in "first".encode_utf16().enumerate() {
        buf[88 + i * 2..88 + i * 2 + 2].copy_from_slice(&ch.to_le_bytes());
    }

    // Entry 1 at off=65440 -> NextEntryOffset = 0, name = "ab" (4 bytes) -> ends at EXACT byte 65532!
    let off1 = 65440usize;
    assert_eq!(off1 % 8, 0);
    assert_eq!(off1 + 88 + 4, buf.len());
    buf[off1..off1 + 4].copy_from_slice(&0u32.to_le_bytes());
    buf[off1 + 40..off1 + 48].copy_from_slice(&(9999i64).to_le_bytes());
    buf[off1 + 56..off1 + 60].copy_from_slice(&(0x20u32).to_le_bytes());
    buf[off1 + 60..off1 + 64].copy_from_slice(&(4u32).to_le_bytes());
    let hi_id: u128 = (0xDEAD_BEEF_u128 << 64) | 0x42;
    buf[off1 + 72..off1 + 88].copy_from_slice(&hi_id.to_le_bytes());
    buf[off1 + 88..off1 + 90].copy_from_slice(&(b'a' as u16).to_le_bytes());
    buf[off1 + 90..off1 + 92].copy_from_slice(&(b'b' as u16).to_le_bytes());

    let mut parsed = Vec::new();
    parse_file_id_extd_dir_info_buffer(&buf, &mut parsed).expect("boundary record must succeed");
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].file_name, "first");
    assert_eq!(parsed[0].size, 1234);
    assert_eq!(parsed[1].file_name, "ab");
    assert_eq!(parsed[1].size, 9999);
    assert_eq!(parsed[1].file_id_128, hi_id);

    // 2. Malformed NextEntryOffset (unaligned = 7) MUST return Err (surfaces partial_error!).
    let mut bad_align = vec![0u8; 128];
    bad_align[0..4].copy_from_slice(&7u32.to_le_bytes());
    bad_align[60..64].copy_from_slice(&2u32.to_le_bytes());
    assert!(parse_file_id_extd_dir_info_buffer(&bad_align, &mut Vec::new()).is_err());

    // 3. FileNameLength exceeding NextEntryOffset record boundary MUST return Err.
    let mut bad_name_len = vec![0u8; 256];
    bad_name_len[0..4].copy_from_slice(&96u32.to_le_bytes());
    bad_name_len[60..64].copy_from_slice(&20u32.to_le_bytes()); // 88 + 20 = 108 > 96
    assert!(parse_file_id_extd_dir_info_buffer(&bad_name_len, &mut Vec::new()).is_err());
}

#[test]
fn b08_athc_and_athq_cache_magics_reject_cross_loading_and_b06_128bit_key_guard() {
    use super::hash_cache::{HashCache, HashCacheKey, CACHE_FILENAME, QUICK_CACHE_FILENAME};

    // B06: Non-zero upper 64 bits (ReFS 128-bit IDs) never alias in 64-bit HashCacheKey!
    let id_a: u128 = (1u128 << 64) | 77;
    let id_b: u128 = (2u128 << 64) | 77;
    assert_ne!(id_a, id_b);
    assert_eq!(HashCacheKey::from_id128(10, id_a, 100, 999), None);
    assert_eq!(HashCacheKey::from_id128(10, id_b, 100, 999), None);
    assert_eq!(HashCacheKey::from_id128(10, 0, 100, 999), None);
    assert_eq!(HashCacheKey::from_id128(0, 77, 100, 999), None);
    assert_eq!(
        HashCacheKey::from_id128(10, 77, 100, 999),
        Some(HashCacheKey {
            vol_serial: 10,
            file_index: 77,
            size: 100,
            mtime_ns: 999,
        })
    );

    // B08: ATHC vs ATHQ magic separation
    let dir = std::env::temp_dir().join(format!(
        "atlas_magic_sep_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let key = HashCacheKey {
        vol_serial: 1,
        file_index: 2,
        size: 3,
        mtime_ns: 4,
    };

    let mut full_c = HashCache::load(&dir);
    full_c.insert(key, [0x11; 32]);
    full_c.save(&dir).unwrap();

    let mut quick_c = HashCache::load_quick(&dir);
    quick_c.insert(key, [0x22; 32]);
    quick_c.save_quick(&dir).unwrap();

    let full_bytes = fs::read(dir.join(CACHE_FILENAME)).unwrap();
    let quick_bytes = fs::read(dir.join(QUICK_CACHE_FILENAME)).unwrap();
    assert_eq!(&full_bytes[..4], b"ATHC");
    assert_eq!(&quick_bytes[..4], b"ATHQ");

    // Swapping files must fail magic verification!
    fs::write(dir.join(CACHE_FILENAME), &quick_bytes).unwrap();
    fs::write(dir.join(QUICK_CACHE_FILENAME), &full_bytes).unwrap();
    assert!(HashCache::load(&dir).is_empty(), "ATHQ bytes must be rejected by ATHC loader");
    assert!(
        HashCache::load_quick(&dir).is_empty(),
        "ATHC bytes must be rejected by ATHQ loader"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn b04_stream_blake3_rejects_size_or_mtime_mismatch_and_b02_mixed_cache_soundness() {
    use super::duplicates::{
        open_verified_local_file, stream_blake3_from_open_file,
        verify_exact_duplicates_with_shared_caches, DupCandidateEntry,
    };
    use super::hash_cache::HashCache;

    let root = std::env::temp_dir().join(format!(
        "atlas_b02_b04_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    fs::create_dir_all(&root).unwrap();

    // 1. B04: Premature EOF (file shorter than expected logical_size) or post-read size mismatch
    // MUST return `None` instead of returning a partial BLAKE3 digest!
    let fpath = root.join("trunc.bin");
    fs::write(&fpath, vec![0xAAu8; 65_536]).unwrap();
    let (mut f, mut expected_id) = open_verified_local_file(&fpath, 0).unwrap();
    expected_id.logical_size = 100_000; // simulate pre-truncation expected size > actual EOF
    assert_eq!(
        stream_blake3_from_open_file(&mut f, &expected_id, false, None),
        None,
        "short read / premature EOF must be rejected"
    );
    drop(f);

    // 2. B02 + B08: Mixed-cache bucket `[A(cached), B(cached), C(uncached_diff)]` retains `[A, B]`,
    // and mutating `B` in-place clears any stale `full_digest`!
    let payload_ab = vec![0x55u8; 300_000];
    let payload_c = vec![0x77u8; 300_000];
    let fa = root.join("a_cached.bin");
    let fb = root.join("b_cached.bin");
    let fc = root.join("c_uncached_other.bin");
    fs::write(&fa, &payload_ab).unwrap();
    fs::write(&fb, &payload_ab).unwrap();

    let hcache = std::sync::RwLock::new(HashCache::default());
    let qcache = std::sync::RwLock::new(HashCache::load_quick(&root));

    // Seed `hcache` with `[A, B]` only.
    let seed_map: DupCandidatesMap = DashMap::new();
    seed_map.insert(
        payload_ab.len() as u64,
        Mutex::new(vec![
            DupCandidateEntry::from_path_times(fa.to_string_lossy().to_string(), 1, 1),
            DupCandidateEntry::from_path_times(fb.to_string_lossy().to_string(), 1, 1),
        ]),
    );
    let (g1, _, cnt1) = verify_exact_duplicates_with_shared_caches(
        seed_map,
        None,
        Some(&hcache),
        Some(&qcache),
        &|_| {},
    );
    assert_eq!(g1.len(), 1);
    assert_eq!(cnt1, 1);

    // Now add uncached `C` (same size, different content) using a fresh empty `qcache`:
    // `[A, B]` have `full_digest` in `hcache` while `C` has neither -> mixed-cache bucket!
    fs::write(&fc, &payload_c).unwrap();
    let fresh_qcache = std::sync::RwLock::new(HashCache::load_quick(&root));
    let mixed_map: DupCandidatesMap = DashMap::new();
    mixed_map.insert(
        payload_ab.len() as u64,
        Mutex::new(vec![
            DupCandidateEntry::from_path_times(fa.to_string_lossy().to_string(), 1, 1),
            DupCandidateEntry::from_path_times(fb.to_string_lossy().to_string(), 1, 1),
            DupCandidateEntry::from_path_times(fc.to_string_lossy().to_string(), 1, 1),
        ]),
    );
    let (g2, _, cnt2) = verify_exact_duplicates_with_shared_caches(
        mixed_map,
        None,
        Some(&hcache),
        Some(&fresh_qcache),
        &|_| {},
    );
    assert_eq!(
        g2.len(),
        1,
        "mixed-cache bucket must still preserve valid cached pair [A, B]"
    );
    assert_eq!(cnt2, 1);

    // Mutate `B` in-place to match neither `A` nor `C` (same size): stale `full_digest` must not survive!
    let mut mutated_b = payload_ab.clone();
    mutated_b[150_000] ^= 0xFF;
    std::thread::sleep(std::time::Duration::from_millis(15));
    fs::write(&fb, &mutated_b).unwrap();
    let mutated_map: DupCandidatesMap = DashMap::new();
    mutated_map.insert(
        payload_ab.len() as u64,
        Mutex::new(vec![
            DupCandidateEntry::from_path_times(fa.to_string_lossy().to_string(), 1, 1),
            DupCandidateEntry::from_path_times(fb.to_string_lossy().to_string(), 1, 1),
            DupCandidateEntry::from_path_times(fc.to_string_lossy().to_string(), 1, 1),
        ]),
    );
    let (g3, _, cnt3) = verify_exact_duplicates_with_shared_caches(
        mutated_map,
        None,
        Some(&hcache),
        Some(&fresh_qcache),
        &|_| {},
    );
    assert!(g3.is_empty(), "mutated B must clear cached full_digest");
    assert_eq!(cnt3, 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn b02_b03_b08_ntfs_changetime_invalidates_warm_cache_even_after_setfiletime_restores_mtime() {
    use super::duplicates::{verify_exact_duplicates_with_shared_caches, DupCandidateEntry};
    use super::hash_cache::HashCache;
    use std::io::{Seek, SeekFrom, Write};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::Storage::FileSystem::{GetFileTime, SetFileTime};

    let root = std::env::temp_dir().join(format!(
        "atlas_changetime_setfiletime_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    fs::create_dir_all(&root).unwrap();

    let payload: Vec<u8> = (0..(512 * 1024))
        .map(|i| ((i * 37 + 13) & 0xFF) as u8)
        .collect();
    let fa = root.join("file_a.bin");
    let fb = root.join("file_b.bin");
    fs::write(&fa, &payload).unwrap();
    fs::write(&fb, &payload).unwrap();

    // Align file B's initial timestamps to file A's exact FILETIMEs before warming caches.
    let (mut orig_ctime, mut orig_atime, mut orig_mtime): (FILETIME, FILETIME, FILETIME) =
        unsafe { std::mem::zeroed() };
    {
        let ha = fs::File::open(&fa).unwrap();
        let ok = unsafe {
            GetFileTime(
                ha.as_raw_handle(),
                &mut orig_ctime,
                &mut orig_atime,
                &mut orig_mtime,
            )
        };
        assert_ne!(ok, 0);
    }
    {
        let hb = fs::OpenOptions::new().write(true).open(&fb).unwrap();
        let ok = unsafe {
            SetFileTime(
                hb.as_raw_handle(),
                &orig_ctime,
                &orig_atime,
                &orig_mtime,
            )
        };
        assert_ne!(ok, 0);
    }

    let make_map = || {
        let m: DupCandidatesMap = DashMap::new();
        m.insert(
            payload.len() as u64,
            Mutex::new(vec![
                DupCandidateEntry::from_path_times(fa.to_string_lossy().to_string(), 100, 100),
                DupCandidateEntry::from_path_times(fb.to_string_lossy().to_string(), 100, 100),
            ]),
        );
        m
    };

    let hcache = std::sync::RwLock::new(HashCache::default());
    let qcache = std::sync::RwLock::new(HashCache::default());

    // 1. Populate warm `HashCache` + `quick_hash_cache` on identical 512 KiB files A & B.
    let (g_warm, rec_warm, cnt_warm) = verify_exact_duplicates_with_shared_caches(
        make_map(),
        None,
        Some(&hcache),
        Some(&qcache),
        &|_| {},
    );
    assert_eq!(g_warm.len(), 1);
    assert_eq!(cnt_warm, 1);
    assert_eq!(rec_warm, payload.len() as u64);

    let mtime_before = fs::metadata(&fb).unwrap().modified().unwrap();

    // 2. Sleep briefly so system FILETIME clock advances, overwrite 1 middle byte in file B
    // (keeping size == 512 KiB), and call Win32 `SetFileTime` to restore file A's exact timestamps!
    std::thread::sleep(std::time::Duration::from_millis(15));
    {
        let mut hb = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&fb)
            .unwrap();
        hb.seek(SeekFrom::Start(256 * 1024)).unwrap();
        let flipped = [payload[256 * 1024] ^ 0xFF];
        hb.write_all(&flipped).unwrap();
        hb.flush().unwrap();
        let ok = unsafe {
            SetFileTime(
                hb.as_raw_handle(),
                &orig_ctime,
                &orig_atime,
                &orig_mtime,
            )
        };
        assert_ne!(ok, 0, "SetFileTime must succeed");
    }

    let mtime_after = fs::metadata(&fb).unwrap().modified().unwrap();
    assert_eq!(
        mtime_before, mtime_after,
        "LastWriteTime was restored to the exact 100-ns tick via SetFileTime"
    );
    assert_eq!(fs::metadata(&fb).unwrap().len(), payload.len() as u64);

    // 3. Re-run with warm caches (`all_have_full` path would fire if ChangeTime were ignored!):
    // NTFS `FILE_BASIC_INFO.ChangeTime` advanced and MUST invalidate the cached key -> 0 groups!
    let (g_after, rec_after, cnt_after) = verify_exact_duplicates_with_shared_caches(
        make_map(),
        None,
        Some(&hcache),
        Some(&qcache),
        &|_| {},
    );
    assert!(
        g_after.is_empty(),
        "in-place edit + SetFileTime mtime restoration must invalidate warm HashCache via ChangeTime"
    );
    assert_eq!(rec_after, 0);
    assert_eq!(cnt_after, 0);

    let _ = fs::remove_dir_all(&root);
}

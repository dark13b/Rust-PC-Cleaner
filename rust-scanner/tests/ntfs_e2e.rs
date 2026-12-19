#![cfg(windows)]

//! Dedicated Windows NTFS E2E safety test suite (#168).
//!
//! Runs strictly inside uniquely named, isolated temporary directories under `%TEMP%`
//! and exercises intermediate NTFS junctions, hardlinks, sparse files, Alternate Data Streams
//! (ADS), `>260`-character extended paths, and Unicode smart-quote filenames (`U+2019`).

use atlas_scanner::action::{
    build_danger_delete_plan, build_duplicate_recycle_plan,
    build_recycle_plan_for_paths_with_data_dir, execute_approved_danger_delete,
    execute_approved_selection, permanent_delete_paths_with_journal, PlanRoute,
};
use atlas_scanner::journal;
use atlas_scanner::safety::{
    canonicalize_with_winapi, check_deletable_for_permanent_delete, check_deletable_with_context,
    to_win32_path, to_win32_wide_null, SafetyContext,
};
use atlas_scanner::scanner::query_hardlink_identity;
use atlas_scanner::settings::{save_settings, AtlasSettings};
use serde_json::json;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_SPARSE_FILE;
use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;
use windows_sys::Win32::System::IO::DeviceIoControl;

struct TempSandbox {
    root: PathBuf,
    data_dir: PathBuf,
    junctions: Vec<PathBuf>,
}

impl TempSandbox {
    fn new(tag: &str) -> Self {
        let raw = env::temp_dir().join(format!(
            "atlas_ntfs_e2e_{}_{}_{}",
            tag,
            std::process::id(),
            journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&raw);
        fs::create_dir_all(&raw).expect("create isolated temp sandbox");
        // Resolve any 8.3 short alias on %TEMP% so Recycle Bin PKEY_DISPLACED_FROM matches.
        let root = canonicalize_with_winapi(&raw).expect("canonical sandbox root");
        let data_dir = root.join("atlas_data");
        fs::create_dir_all(&data_dir).expect("create sandbox data_dir");
        Self {
            root,
            data_dir,
            junctions: Vec::new(),
        }
    }

    fn enable_danger_mode(&self) {
        let settings = AtlasSettings {
            danger_mode_enabled: true,
            danger_mode_expires_at_unix: Some(
                atlas_scanner::settings::current_unix_secs()
                    .saturating_add(atlas_scanner::settings::DANGER_MODE_TTL_SECS),
            ),
            ..Default::default()
        };
        save_settings(&self.data_dir, &settings).expect("enable danger mode in sandbox");
    }

    fn create_junction(&mut self, link: &Path, target: &Path) {
        let status = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .status()
            .expect("spawn cmd /C mklink /J");
        assert!(
            status.success(),
            "mklink /J failed for {} -> {}",
            link.display(),
            target.display()
        );
        self.junctions.push(link.to_path_buf());
    }
}

fn remove_tree_long_safe(path: &Path) {
    let win = to_win32_path(path);
    let Ok(meta) = fs::symlink_metadata(&win) else {
        return;
    };
    if meta.is_dir() {
        if let Ok(rd) = fs::read_dir(&win) {
            for entry in rd.flatten() {
                remove_tree_long_safe(&path.join(entry.file_name()));
            }
        }
        let _ = fs::remove_dir(&win);
    } else {
        if let Ok(mut perms) = fs::metadata(&win).map(|m| m.permissions()) {
            if perms.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                let _ = fs::set_permissions(&win, perms);
            }
        }
        let _ = fs::remove_file(&win);
    }
}

impl Drop for TempSandbox {
    fn drop(&mut self) {
        for j in self.junctions.drain(..).rev() {
            let _ = fs::remove_dir(to_win32_path(&j));
        }
        remove_tree_long_safe(&self.root);
    }
}

#[test]
fn ntfs_intermediate_directory_junction_blocks_root_escape() {
    let mut sb = TempSandbox::new("junction");
    sb.enable_danger_mode();

    let outside = sb.root.join("outside_secret");
    let workspace = sb.root.join("workspace");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&workspace).unwrap();

    let secret = outside.join("victim.txt");
    fs::write(&secret, b"MUST NEVER ESCAPE ROOT").unwrap();

    let junction = workspace.join("sub_junc");
    sb.create_junction(&junction, &outside);

    let ctx = SafetyContext::for_data_dir(Some(&sb.data_dir));

    // 1. Direct junction target is blocked as reparse_point
    let err_junc =
        check_deletable_with_context(&junction, &ctx).expect_err("junction itself must be blocked");
    assert_eq!(err_junc.code, "reparse_point");

    // 2. Parent workspace containing an embedded junction is blocked (fail-closed)
    let err_parent = check_deletable_with_context(&workspace, &ctx)
        .expect_err("workspace containing embedded junction must be blocked");
    assert_eq!(err_parent.code, "embedded_reparse_point");

    let err_perm_parent = check_deletable_for_permanent_delete(&workspace, &ctx)
        .expect_err("Danger Mode must also block workspace with embedded junction");
    assert_eq!(err_perm_parent.code, "embedded_reparse_point");

    // 3. Danger Mode deletion of workspace or junction leaves outside/victim.txt untouched
    let del_res = permanent_delete_paths_with_journal(
        &[
            workspace.to_string_lossy().to_string(),
            junction.to_string_lossy().to_string(),
        ],
        &sb.data_dir,
        Some("ntfs_e2e junction test"),
        None,
    );
    assert_eq!(del_res["deleted_count"], 0, "del_res: {del_res}");
    assert_eq!(
        fs::read(&secret).expect("outside secret must survive"),
        b"MUST NEVER ESCAPE ROOT"
    );

    // 4. User exclusion on `outside` MUST catch traversed path through `sub_junc/victim.txt`
    let excluded_settings = AtlasSettings {
        danger_mode_enabled: true,
        danger_mode_expires_at_unix: Some(
            atlas_scanner::settings::current_unix_secs()
                .saturating_add(atlas_scanner::settings::DANGER_MODE_TTL_SECS),
        ),
        exclusions: vec![outside.to_string_lossy().to_string()],
        ..Default::default()
    };
    save_settings(&sb.data_dir, &excluded_settings).unwrap();
    let ctx_ex = SafetyContext::for_data_dir(Some(&sb.data_dir));
    let traversed = junction.join("victim.txt");
    let err_trav = check_deletable_with_context(&traversed, &ctx_ex)
        .expect_err("canonicalization must enforce user exclusion across intermediate junction");
    assert_eq!(err_trav.code, "user_excluded");
    assert!(secret.exists());
}

#[test]
fn ntfs_hardlinks_preserve_last_copy_and_unlink_safely() {
    let sb = TempSandbox::new("hardlink");
    sb.enable_danger_mode();

    let copy_a = sb.root.join("dup_a.tmp");
    let copy_b = sb.root.join("dup_b.tmp");
    let payload = b"NTFS hardlink shared inode payload - 0123456789";
    fs::write(&copy_a, payload).unwrap();
    fs::hard_link(&copy_a, &copy_b).expect("create NTFS hardlink");

    let id_a = query_hardlink_identity(&copy_a).expect("identity a");
    let id_b = query_hardlink_identity(&copy_b).expect("identity b");
    assert_eq!(id_a.0, id_b.0, "volume serial must match");
    assert_eq!(id_a.1, id_b.1, "file index must match for hardlinks");
    assert_eq!(id_a.2, 2, "link count must be 2");

    // Duplicate proof must refuse to treat hardlinks of the same inode as independent survivors
    let hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let dup_report = json!({
        "verified_groups": [{
            "hash_sha256": hash,
            "file_size_mb": 0.01,
            "category": "Temp",
            "files": [
                { "name": "dup_a.tmp", "path": copy_a.to_string_lossy(), "is_recommended_keep": false },
                { "name": "dup_b.tmp", "path": copy_b.to_string_lossy(), "is_recommended_keep": true },
            ]
        }]
    });
    fs::write(
        sb.data_dir.join("duplicates.json"),
        serde_json::to_vec_pretty(&dup_report).unwrap(),
    )
    .unwrap();

    let (stored_dup, _body) = build_duplicate_recycle_plan(
        &sb.data_dir,
        &[copy_a.to_string_lossy().to_string()],
        Some(hash),
    );
    assert!(
        stored_dup.items[0].blocked_reason.is_some(),
        "Hardlink pair without an independent copy MUST be blocked from duplicate cleanup"
    );

    // Unlinking one hardlink directly via Danger Mode (after removing duplicates.json)
    // preserves the sibling link's bytes intact.
    fs::remove_file(sb.data_dir.join("duplicates.json")).unwrap();
    let del = permanent_delete_paths_with_journal(
        &[copy_a.to_string_lossy().to_string()],
        &sb.data_dir,
        Some("hardlink single unlink"),
        None,
    );
    assert_eq!(del["ok"], true, "del: {del}");
    assert_eq!(del["deleted_count"], 1);
    assert!(!copy_a.exists());
    assert!(copy_b.exists(), "sibling hardlink must survive intact");
    assert_eq!(fs::read(&copy_b).unwrap(), payload);
    assert_eq!(query_hardlink_identity(&copy_b).unwrap().2, 1);
}

#[test]
fn ntfs_sparse_file_safety_and_recycle_roundtrip() {
    let sb = TempSandbox::new("sparse");
    sb.enable_danger_mode();

    let sparse_path = sb.root.join("sparse_cache.tmp");
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(&sparse_path)
        .expect("create sparse candidate");

    let mut bytes_returned: u32 = 0;
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle() as _,
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut bytes_returned,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(ok, 0, "FSCTL_SET_SPARSE should succeed on NTFS");

    // Write small prefix, leave a 256 KiB sparse hole, write small suffix
    file.write_all(b"SPARSE_HEAD").unwrap();
    file.seek(SeekFrom::Start(256 * 1024)).unwrap();
    file.write_all(b"SPARSE_TAIL").unwrap();
    file.sync_all().unwrap();
    drop(file);

    let meta = fs::symlink_metadata(&sparse_path).unwrap();
    assert_ne!(
        meta.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE,
        0,
        "FILE_ATTRIBUTE_SPARSE_FILE must be set"
    );
    let expected_bytes = fs::read(&sparse_path).unwrap();
    assert_eq!(expected_bytes.len(), 256 * 1024 + 11);

    // Recycle Bin round-trip via approved plan + journal restore
    let p_str = sparse_path.to_string_lossy().to_string();
    let (plan, _) = build_recycle_plan_for_paths_with_data_dir(
        std::slice::from_ref(&p_str),
        Some(&sb.data_dir),
    );
    assert_eq!(plan.items[0].blocked_reason, None);
    let ids = vec![plan.items[0].id.clone()];
    let approval = plan
        .approve(plan.plan_id(), &ids, PlanRoute::Recycle, &sb.data_dir)
        .expect("approve sparse recycle");
    let exec = execute_approved_selection(approval);
    assert_eq!(exec["succeeded"], 1, "exec: {exec}");
    assert!(!sparse_path.exists());

    let session_id = exec["session_id"].as_str().expect("session_id");
    let restored =
        journal::restore_items(&sb.data_dir, Some(session_id), None).expect("restore sparse file");
    assert_eq!(
        restored.restored_count, 1,
        "restored: {:?}",
        restored.results
    );
    assert!(sparse_path.exists());
    assert_eq!(
        fs::read(&sparse_path).unwrap(),
        expected_bytes,
        "restored sparse file bytes must be identical"
    );
}

#[test]
fn ntfs_alternate_data_streams_block_protected_ext_and_roundtrip_safe_file() {
    let sb = TempSandbox::new("ads");
    let ctx = SafetyContext::for_data_dir(Some(&sb.data_dir));

    // 1. Protected .rvt file with ADS: both primary file and `:ads` path MUST be blocked
    let rvt = sb.root.join("bridge_master.rvt");
    fs::write(&rvt, b"revit primary stream").unwrap();
    let rvt_ads = PathBuf::from(format!("{}:hidden_meta", rvt.to_string_lossy()));
    fs::write(&rvt_ads, b"ads payload").unwrap();

    let err_primary = check_deletable_with_context(&rvt, &ctx)
        .expect_err("protected .rvt primary must be blocked");
    assert_eq!(err_primary.code, "protected_pro_asset");

    let err_ads = check_deletable_with_context(&rvt_ads, &ctx)
        .expect_err("ADS on protected .rvt must not bypass extension protection");
    assert_eq!(err_ads.code, "protected_pro_asset");

    // 2. Safe temp file with an attached ADS round-trips through Recycle Bin intact
    let note = sb.root.join("ads_note.tmp");
    let note_ads = PathBuf::from(format!("{}:extra_tag", note.to_string_lossy()));
    fs::write(&note, b"primary stream content").unwrap();
    fs::write(&note_ads, b"alternate stream content").unwrap();

    let p_str = note.to_string_lossy().to_string();
    let (plan, _) = build_recycle_plan_for_paths_with_data_dir(
        std::slice::from_ref(&p_str),
        Some(&sb.data_dir),
    );
    assert_eq!(plan.items[0].blocked_reason, None);
    let ids = vec![plan.items[0].id.clone()];
    let approval = plan
        .approve(plan.plan_id(), &ids, PlanRoute::Recycle, &sb.data_dir)
        .expect("approve ads note recycle");
    let exec = execute_approved_selection(approval);
    assert_eq!(exec["succeeded"], 1, "exec: {exec}");
    assert!(!note.exists());

    let session_id = exec["session_id"].as_str().expect("session_id");
    let restored =
        journal::restore_items(&sb.data_dir, Some(session_id), None).expect("restore ads note");
    assert_eq!(
        restored.restored_count, 1,
        "restored: {:?}",
        restored.results
    );
    assert_eq!(fs::read(&note).unwrap(), b"primary stream content");
    assert_eq!(
        fs::read(&note_ads).unwrap(),
        b"alternate stream content",
        "NTFS ADS should survive Recycle Bin round-trip"
    );
}

#[test]
fn ntfs_long_paths_over_260_chars_safety_and_danger_delete() {
    let sb = TempSandbox::new("longpath");
    sb.enable_danger_mode();

    let seg = "deep_ntfs_segment_0123456789_abcdefghijklmnop";
    let deep_dir = sb.root.join(seg).join(seg).join(seg).join(seg).join(seg);
    let deep_file = deep_dir.join("ephemeral_long_cache.tmp");
    let deep_protected = deep_dir.join("protected_long_model.rvt");

    assert!(
        deep_file.to_string_lossy().len() > 260,
        "expected >260 chars, got {}",
        deep_file.to_string_lossy().len()
    );
    assert!(
        to_win32_path(&deep_file)
            .to_string_lossy()
            .starts_with(r"\\?\"),
        "to_win32_path must apply extended prefix for >260 char path"
    );
    assert!(!to_win32_wide_null(&deep_file).is_empty());

    fs::create_dir_all(to_win32_path(&deep_dir)).expect("create >260-char dir");
    fs::write(to_win32_path(&deep_file), b"long path cache bytes").expect("write deep file");
    fs::write(to_win32_path(&deep_protected), b"revit model").expect("write deep rvt");

    // Canonicalization works and returns clean display path without \\?\
    let canon = canonicalize_with_winapi(&deep_file).expect("canonicalize >260-char file");
    assert!(!canon.to_string_lossy().starts_with(r"\\?\"));

    let ctx = SafetyContext::for_data_dir(Some(&sb.data_dir));
    // Protected .rvt at >260 chars is blocked directly AND blocks ancestor directory walk
    assert_eq!(
        check_deletable_with_context(&deep_protected, &ctx)
            .expect_err("deep .rvt must be blocked")
            .code,
        "protected_pro_asset"
    );
    assert_eq!(
        check_deletable_with_context(&sb.root.join(seg), &ctx)
            .expect_err("ancestor of deep .rvt must be blocked")
            .code,
        "protected_descendant"
    );

    // Safe >260-char file passes safety and deletes cleanly via Danger Mode
    let target =
        check_deletable_for_permanent_delete(&deep_file, &ctx).expect("deep safe file allowed");
    assert_eq!(target.size_bytes, 21);

    let p_str = deep_file.to_string_lossy().to_string();
    let (stored, body) =
        build_danger_delete_plan(std::slice::from_ref(&p_str), &sb.data_dir).expect("danger plan");
    assert_eq!(body["executable_count"], 1, "body: {body}");
    let challenge = body["challenge_code"].as_str().unwrap().to_string();
    let ids = vec![stored.items[0].id.clone()];
    let approval = stored
        .approve_danger(stored.plan_id(), &ids, &challenge, &sb.data_dir)
        .expect("approve deep danger delete");
    let exec = execute_approved_danger_delete(approval, Some("long path e2e"));
    assert_eq!(exec["ok"], true, "exec: {exec}");
    assert_eq!(exec["deleted_count"], 1);
    assert!(
        fs::symlink_metadata(to_win32_path(&deep_file)).is_err(),
        ">260-char file must be deleted"
    );
    assert!(
        fs::symlink_metadata(to_win32_path(&deep_protected)).is_ok(),
        ">260-char protected .rvt must survive untouched"
    );
}

#[test]
fn ntfs_unicode_smart_quotes_recycle_roundtrip_and_protected_block() {
    let sb = TempSandbox::new("unicode");
    let ctx = SafetyContext::for_data_dir(Some(&sb.data_dir));

    // Filename containing Unicode right single quotation mark (U+2019), curly double quotes, and Arabic
    let smart_name = "O\u{2019}Connor\u{2019}s \u{201C}Draft\u{201D} \u{062A}\u{0642}\u{0631}\u{064A}\u{0631}.tmp";
    let smart_file = sb.root.join(smart_name);
    let payload = "Smart quote payload — O\u{2019}Connor\u{2019}s test bytes".as_bytes();
    fs::write(&smart_file, payload).expect("write unicode smart-quote file");

    // Protected CAD/BIM file with smart quote in filename MUST still be blocked
    let smart_rvt = sb.root.join("O\u{2019}Connor\u{2019}s Tower.rvt");
    fs::write(&smart_rvt, b"protected revit").unwrap();
    assert_eq!(
        check_deletable_with_context(&smart_rvt, &ctx)
            .expect_err("smart-quote .rvt must be blocked")
            .code,
        "protected_pro_asset"
    );

    // Full COM IFileOperation Recycle Bin + journal restore round-trip
    let p_str = smart_file.to_string_lossy().to_string();
    let (plan, _) = build_recycle_plan_for_paths_with_data_dir(
        std::slice::from_ref(&p_str),
        Some(&sb.data_dir),
    );
    assert_eq!(plan.items[0].blocked_reason, None);
    let ids = vec![plan.items[0].id.clone()];
    let approval = plan
        .approve(plan.plan_id(), &ids, PlanRoute::Recycle, &sb.data_dir)
        .expect("approve unicode recycle");
    let exec = execute_approved_selection(approval);
    assert_eq!(exec["succeeded"], 1, "exec: {exec}");
    assert!(!smart_file.exists());

    let session_id = exec["session_id"].as_str().expect("session_id");
    let restored = journal::restore_items(&sb.data_dir, Some(session_id), None)
        .expect("restore unicode smart-quote file");
    assert_eq!(
        restored.restored_count, 1,
        "restored: {:?}",
        restored.results
    );
    assert!(
        smart_file.exists(),
        "smart-quote file must be restored to exact original Unicode path"
    );
    assert_eq!(
        fs::read(&smart_file).unwrap(),
        payload,
        "restored Unicode file bytes must match byte-for-byte"
    );
}

#[test]
fn ntfs_recycle_bin_supports_248_to_259_char_paths_without_extended_prefix_regression() {
    let sb = TempSandbox::new("recycle_248");

    // Build a path strictly in the 248..=259-char window where `to_win32_wide_null` prepends `\\?\`,
    // which previously caused `SHCreateItemFromParsingName` to fail with `E_INVALIDARG`.
    let mut dir = sb.root.clone();
    while dir.to_string_lossy().len() < 215 {
        dir = dir.join("seg_0123456789_abcdefgh");
    }
    fs::create_dir_all(to_win32_path(&dir)).expect("create 248..259 parent dir");
    let current_dir_len = dir.to_string_lossy().len();
    let target_total_len = 252usize;
    let stem_len = target_total_len
        .saturating_sub(current_dir_len + 1 + ".tmp".len())
        .max(4);
    let fname = format!("{}.tmp", "a".repeat(stem_len));
    let near_max_file = dir.join(&fname);
    let path_len = near_max_file.to_string_lossy().encode_utf16().count();
    assert!(
        (248..=259).contains(&path_len),
        "expected path UTF-16 length in 248..=259, got {} ({})",
        path_len,
        near_max_file.display()
    );
    assert!(
        to_win32_path(&near_max_file)
            .to_string_lossy()
            .starts_with(r"\\?\"),
        "sanity check: to_win32_path adds \\\\?\\ at >=248 chars"
    );

    let payload = b"recycle bin 248-259 char regression payload";
    fs::write(to_win32_path(&near_max_file), payload).expect("write 252-char file");

    let p_str = near_max_file.to_string_lossy().to_string();
    let (plan, _) = build_recycle_plan_for_paths_with_data_dir(
        std::slice::from_ref(&p_str),
        Some(&sb.data_dir),
    );
    assert_eq!(plan.items[0].blocked_reason, None);
    let ids = vec![plan.items[0].id.clone()];
    let approval = plan
        .approve(plan.plan_id(), &ids, PlanRoute::Recycle, &sb.data_dir)
        .expect("approve 252-char recycle");
    let exec = execute_approved_selection(approval);
    assert_eq!(
        exec["succeeded"], 1,
        "248..=259-char path must recycle via SHCreateItemFromParsingName without \\\\?\\: {exec}"
    );
    assert!(fs::symlink_metadata(to_win32_path(&near_max_file)).is_err());

    let session_id = exec["session_id"].as_str().expect("session_id");
    let restored = journal::restore_items(&sb.data_dir, Some(session_id), None)
        .expect("restore 252-char file");
    assert_eq!(
        restored.restored_count, 1,
        "restored: {:?}",
        restored.results
    );
    assert_eq!(
        fs::read(to_win32_path(&near_max_file)).unwrap(),
        payload,
        "252-char file must round-trip cleanly through Recycle Bin"
    );

    // Also verify >259-char Recycle Bin either succeeds cleanly (when 8.3 short names exist)
    // OR returns an actionable error explaining Windows Shell's 260-char limit without deleting the file.
    let seg = "very_long_recycle_segment_0123456789_abcdefgh";
    let over_dir = sb.root.join(seg).join(seg).join(seg).join(seg).join(seg);
    let over_file = over_dir.join("over_260_recycle_target.tmp");
    assert!(over_file.to_string_lossy().encode_utf16().count() > 260);
    fs::create_dir_all(to_win32_path(&over_dir)).expect("create >260 dir");
    fs::write(to_win32_path(&over_file), b"over 260 payload").expect("write >260 file");

    let over_str = over_file.to_string_lossy().to_string();
    let (over_plan, _) = build_recycle_plan_for_paths_with_data_dir(
        std::slice::from_ref(&over_str),
        Some(&sb.data_dir),
    );
    let over_ids = vec![over_plan.items[0].id.clone()];
    let over_approval = over_plan
        .approve(
            over_plan.plan_id(),
            &over_ids,
            PlanRoute::Recycle,
            &sb.data_dir,
        )
        .expect("approve >260 recycle");
    let over_exec = execute_approved_selection(over_approval);
    if over_exec["succeeded"] == 1 {
        // Short-path fallback succeeded; restore so Recycle Bin stays clean.
        if let Some(sid) = over_exec["session_id"].as_str() {
            let _ = journal::restore_items(&sb.data_dir, Some(sid), None);
        }
    } else {
        // 8.3 short names unavailable: error must clearly explain Windows Shell's 260-char limit and keep file intact.
        let logs = over_exec["logs"].to_string();
        assert!(
            logs.contains("259") || logs.contains("260"),
            "Expected actionable 259/260-char Recycle Bin limit message, got: {over_exec}"
        );
        assert!(
            fs::symlink_metadata(to_win32_path(&over_file)).is_ok(),
            ">260-char file must remain intact on clean Recycle Bin failure"
        );
    }
}

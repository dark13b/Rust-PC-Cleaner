use super::plan_types::capture_live_snapshot;
use super::*;
use crate::paths::atomic_write_json;
use serde_json::json;
use std::env;
use std::fs;

#[test]
fn blocks_protected_windows_system_paths() {
    let protected = [
        r"C:\Windows\System32\ntdll.dll",
        r"c:\windows\explorer.exe",
        r"C:\WINDOWS",
        r"C:\Program Files\Common Files\app.dll",
        r"C:\Program Files (x86)\Legacy\tool.exe",
        r"C:\ProgramData\Microsoft\Windows Defender\scan.dat",
        r"C:\Recovery\WindowsRE\winre.wim",
        r"C:\System Volume Information\tracking.log",
        "C:/Windows/System32/cmd.exe",
        r"\\?\C:\Program Files\App\bin.exe",
    ];
    for path in protected {
        assert_eq!(
            is_protected_path(path),
            Some("Protected Windows System Path"),
            "Expected system path to be blocked: {}",
            path
        );
    }
}

#[test]
fn allows_safe_user_paths_with_similar_prefixes() {
    let safe = [
        r"C:\WindowsBackup\old.zip",
        r"C:\ProgramDataArchive\notes.txt",
        r"D:\Downloads\installer.exe",
        r"C:\Users\Demo\Downloads\video.mp4",
    ];
    for path in safe {
        assert_eq!(
            is_protected_path(path),
            None,
            "Expected non-system path to be allowed: {}",
            path
        );
    }
}

#[test]
fn blocks_protected_engineering_and_creative_extensions_case_insensitively() {
    let extensions = [
        ".dwg",
        ".rvt",
        ".ifc",
        ".edb",
        ".blend",
        ".uproject",
        ".psd",
        ".ai",
        ".skp",
        ".prproj",
        ".aep",
        ".drp",
    ];
    for ext in extensions {
        let lower = format!(r"D:\Projects\asset{}", ext);
        let upper = format!(r"D:\Projects\ASSET{}", ext.to_uppercase());
        let mixed = format!(r"D:\Projects\Asset.{}", ext[1..].to_uppercase());
        assert_eq!(
            is_protected_path(&lower),
            Some("Protected Engineering/Creative Source Asset")
        );
        assert_eq!(
            is_protected_path(&upper),
            Some("Protected Engineering/Creative Source Asset")
        );
        assert_eq!(
            is_protected_path(&mixed),
            Some("Protected Engineering/Creative Source Asset")
        );
    }
}

#[test]
fn parses_english_and_arabic_prompts_and_thresholds() {
    assert_eq!(
        extract_mb_threshold("delete duplicates over 100mb"),
        Some(100.0)
    );
    assert_eq!(
        extract_mb_threshold("clean files larger than 250 MB"),
        Some(250.0)
    );
    assert_eq!(extract_mb_threshold("remove videos > 1.5gb"), Some(1536.0));
    assert_eq!(
        extract_mb_threshold("prune caches above 2 GB,"),
        Some(2048.0)
    );
    assert_eq!(extract_mb_threshold("list all duplicates"), None);

    assert_eq!(
        extract_mb_threshold("احذف الملفات المكررة أكبر من 50 ميجا"),
        Some(50.0)
    );
    assert_eq!(
        extract_mb_threshold("نظف الملفات أكثر من 2 جيجا"),
        Some(2048.0)
    );
    assert_eq!(extract_mb_threshold("حذف 500 ميغا"), Some(500.0));
    assert_eq!(extract_mb_threshold("تنظيف 1.5 غيغا"), Some(1536.0));
    assert_eq!(extract_mb_threshold("امسح الملفات فوق 75ميجا"), Some(75.0));

    assert!(prompt_wants_mutation("Delete large duplicates"));
    assert!(prompt_wants_mutation("Clean temp folder"));
    assert!(prompt_wants_mutation("Recycle old installers"));
    assert!(prompt_wants_mutation("Prune inactive worktrees"));
    assert!(prompt_wants_mutation("احذف الملفات المكررة"));
    assert!(prompt_wants_mutation("نظف الملفات المؤقتة"));
    assert!(prompt_wants_mutation("امسح الكاش"));
    assert!(prompt_wants_mutation("ازل النسخ الزائدة"));

    assert!(!prompt_wants_mutation("show largest files"));
    assert!(!prompt_wants_mutation("عرض الملفات الكبيرة"));
}

#[test]
fn validates_path_edge_cases_traversal_empty_and_nonexistent() {
    assert_eq!(is_protected_path(""), Some("Empty Path"));
    assert_eq!(is_protected_path("   \t\n  "), Some("Empty Path"));
    assert_eq!(
        is_protected_path(r"C:\Users\Demo\..\..\Windows\System32\cmd.exe"),
        Some("Protected Windows System Path")
    );
    assert_eq!(
        is_protected_path("C:/Temp/../Program Files/app.exe"),
        Some("Protected Windows System Path")
    );
    assert_eq!(
        is_protected_path(r"..\..\secret.txt"),
        Some("Path Traversal Blocked")
    );
    assert_eq!(
        is_protected_path(r"D:\Workspace\..\other.zip"),
        Some("Path Traversal Blocked")
    );

    let isolated = env::temp_dir().join(crate::journal::new_item_id());
    let nonexistent = isolated.join("missing_file.tmp");
    let protected = isolated.join("drawing.DWG");
    assert!(!isolated.exists());
    let mut plan_items = vec![
        PlannedItem {
            id: "TEST-NONEXIST".to_string(),
            kind: "recycle_file".to_string(),
            label: "missing_file.tmp".to_string(),
            target: nonexistent.to_string_lossy().into_owned(),
            size_mb: 12.5,
            reason: "Test non-existent target".to_string(),
            risk: "safe".to_string(),
            category: "Test".to_string(),
            excluded_by_rule: false,
            exists_live: false,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: None,
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        },
        PlannedItem {
            id: "TEST-PROTECTED".to_string(),
            kind: "recycle_file".to_string(),
            label: "drawing.dwg".to_string(),
            target: protected.to_string_lossy().into_owned(),
            size_mb: 5.0,
            reason: "Test protected extension".to_string(),
            risk: "advanced".to_string(),
            category: "Test".to_string(),
            excluded_by_rule: false,
            exists_live: false,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: None,
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        },
        PlannedItem {
            id: "TEST-EMPTY".to_string(),
            kind: "recycle_file".to_string(),
            label: "empty".to_string(),
            target: "".to_string(),
            size_mb: 1.0,
            reason: "Test empty target".to_string(),
            risk: "moderate".to_string(),
            category: "Test".to_string(),
            excluded_by_rule: false,
            exists_live: false,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: None,
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        },
    ];

    // A missing preview entry is rejected before per-path validation.
    let rejected = execute_plan_items(plan_items.clone());
    let blocked = rejected["logs"].as_array().expect("preview rejection logs");
    assert_eq!(blocked.len(), 3);
    for row in blocked {
        assert_eq!(row["ok"], false);
        assert_eq!(
            row["message"],
            "Item was excluded or missing in the reviewed preview"
        );
    }

    // Simulate targets that were present when reviewed, then disappeared.
    // No fixture path exists on disk. Keep the original path-specific assertions.
    for item in &mut plan_items {
        item.exists_live = true;
    }
    let res = execute_plan_items(plan_items);
    assert_eq!(res["succeeded"].as_u64(), Some(0));
    assert_eq!(res["failed"].as_u64(), Some(3));
    let logs = res["logs"].as_array().expect("logs array");
    assert_eq!(logs.len(), 3);
    assert_eq!(logs[0]["ok"].as_bool(), Some(false));
    assert!(logs[0]["message"]
        .as_str()
        .unwrap_or("")
        .contains("not found"));
    assert_eq!(logs[1]["ok"].as_bool(), Some(false));
    assert!(logs[1]["message"]
        .as_str()
        .unwrap_or("")
        .contains("Blocked"));
    assert_eq!(logs[2]["ok"].as_bool(), Some(false));
    assert!(logs[2]["message"]
        .as_str()
        .unwrap_or("")
        .contains("Empty Path"));
}

#[test]
fn projects_plan_interpolates_dynamic_protected_file_count() {
    let dir = env::temp_dir().join(format!("atlas_action_pro_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    atomic_write_json(
        &dir.join("projects.json"),
        &json!({
            "summary": { "total_protected_files": 42 },
            "project_caches": []
        }),
    )
    .unwrap();

    let plan = build_section_plan(&dir, "projects", "clean project caches");
    let summary = plan["summary"].as_str().unwrap_or("");
    assert!(summary.contains("All 42 engineering/creative source assets"));
    assert!(!summary.contains("10,126"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn parses_kb_mb_gb_tb_and_arabic_size_units_with_overflow_guard() {
    assert_eq!(extract_mb_threshold("delete files > 512 KB"), Some(0.5));
    assert_eq!(extract_mb_threshold("clean logs over 512kb"), Some(0.5));
    assert_eq!(extract_mb_threshold("remove files > 0.5 GB"), Some(512.0));
    assert_eq!(
        extract_mb_threshold("find archives > 1.5 TB"),
        Some(1.5 * 1024.0 * 1024.0)
    );
    assert_eq!(
        extract_size_threshold_bytes("clean > 512 KB"),
        Some(512 * 1024)
    );
    assert_eq!(
        extract_size_threshold_bytes("clean > 0.5 GB"),
        Some(512 * 1024 * 1024)
    );
    assert_eq!(
        extract_size_threshold_bytes("clean > 1.5 TB"),
        Some(1_649_267_441_664)
    );

    // Arabic KB / MB / GB / TB units
    assert_eq!(
        extract_mb_threshold("احذف الملفات أكبر من 512 كيلوبايت"),
        Some(0.5)
    );
    assert_eq!(extract_mb_threshold("نظف أكثر من 1024 كيلو"), Some(1.0));
    assert_eq!(
        extract_mb_threshold("احذف أكبر من 250 ميجابايت"),
        Some(250.0)
    );
    assert_eq!(
        extract_mb_threshold("نظف ملفات فوق 2 جيجابايت"),
        Some(2048.0)
    );
    assert_eq!(
        extract_mb_threshold("امسح أكبر من 1.5 تيرابايت"),
        Some(1.5 * 1024.0 * 1024.0)
    );
    assert_eq!(extract_mb_threshold("حذف 1تيرا"), Some(1024.0 * 1024.0));

    // Overflow / invalid guards
    assert_eq!(extract_mb_threshold("delete > 999999999999 TB"), None);
    assert_eq!(extract_mb_threshold("delete > 1e308 GB"), None);
    assert_eq!(
        extract_size_threshold_bytes("delete > 999999999999 TB"),
        None
    );
}

#[test]
fn recognizes_multilingual_action_and_target_synonyms() {
    // Mutation synonyms across 8 languages
    let mutation_prompts = [
        "Clean old cache files",                       // English
        "احذف الملفات المكررة",                        // Arabic
        "Alte Duplikate löschen und Cache bereinigen", // German
        "Eliminar duplicados y limpiar caché",         // Spanish
        "清理重复文件和临时缓存",                      // Chinese
        "Yinelenen dosyaları sil ve önbellek temizle", // Turkish
        "重複ファイルを削除してキャッシュをクリーン",  // Japanese
        "중복 파일 삭제 및 임시 캐시 정리",            // Korean
    ];
    for p in mutation_prompts {
        assert!(
            prompt_wants_mutation(p),
            "Expected mutation intent for prompt: {}",
            p
        );
    }

    // Category synonyms
    assert!(prompt_mentions_duplicates("Duplikate löschen"));
    assert!(prompt_mentions_duplicates("Eliminar duplicados"));
    assert!(prompt_mentions_duplicates("清理重复文件"));
    assert!(prompt_mentions_duplicates("Yinelenen dosyaları sil"));
    assert!(prompt_mentions_duplicates("重複ファイルを削除"));
    assert!(prompt_mentions_duplicates("중복 파일 삭제"));

    assert!(prompt_mentions_cache("Zwischenspeicher leeren"));
    assert!(prompt_mentions_cache("Limpiar caché"));
    assert!(prompt_mentions_cache("清空缓存"));
    assert!(prompt_mentions_cache("Önbellek temizle"));
    assert!(prompt_mentions_cache("キャッシュ削除"));
    assert!(prompt_mentions_cache("캐시 정리"));

    assert!(prompt_mentions_temp("Temporäre Dateien entfernen"));
    assert!(prompt_mentions_temp("Borrar archivos temporales"));
    assert!(prompt_mentions_temp("清理临时文件"));
    assert!(prompt_mentions_temp("Geçici dosyaları sil"));
    assert!(prompt_mentions_temp("一時ファイルを削除"));
    assert!(prompt_mentions_temp("임시 파일 제거"));

    assert!(prompt_mentions_worktrees("Arbeitsbaum entfernen"));
    assert!(prompt_mentions_worktrees("清理工作树"));
    assert!(prompt_mentions_worktrees("ワークツリーを整理"));
    assert!(prompt_mentions_worktrees("워크트리 정리"));

    assert!(prompt_mentions_branches("Gemergte Zweige löschen"));
    assert!(prompt_mentions_branches("Eliminar ramas fusionadas"));
    assert!(prompt_mentions_branches("清理已合并分支"));
    assert!(prompt_mentions_branches("فروع مدمجة"));
    assert!(prompt_mentions_branches("マージ済みブランチを削除"));
    assert!(prompt_mentions_branches("병합된 브랜치 삭제"));
}

#[test]
fn parses_age_thresholds_and_extension_filters_while_blocking_protected_assets() {
    let _bin = crate::safety::bin_fixture::capacity(1 << 40);
    assert_eq!(extract_age_days_threshold("delete logs > 90d"), Some(90));
    assert_eq!(extract_age_days_threshold("clean archives > 1y"), Some(365));
    assert_eq!(
        extract_age_days_threshold("remove files older than 30 days"),
        Some(30)
    );
    assert_eq!(
        extract_age_days_threshold("احذف الملفات أقدم من 90 يوم"),
        Some(90)
    );
    assert_eq!(
        extract_age_days_threshold("archive files older than 6 months"),
        Some(180)
    );

    assert_eq!(
        extract_extension_filters("clean *.log and *.tmp files > 50 MB"),
        vec![".log".to_string(), ".tmp".to_string()]
    );
    assert_eq!(
        extract_extension_filters("delete *.ZIP, *.dwg, *.psd, *.blend > 0.5 GB"),
        vec![
            ".zip".to_string(),
            ".dwg".to_string(),
            ".psd".to_string(),
            ".blend".to_string()
        ]
    );

    // End-to-end plan verification: even when prompt explicitly matches *.dwg, *.psd, *.blend,
    // protected extensions MUST remain strictly blocked!
    let dir = env::temp_dir().join(format!("atlas_ext_filter_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // ATLAS protects its own data root. Keep test candidates outside that scope.
    let data_dir = dir.join("state");
    fs::create_dir(&data_dir).unwrap();
    let log_file = dir.join("old.log");
    let dwg_file = dir.join("blueprint.dwg");
    let psd_file = dir.join("poster.psd");
    let blend_file = dir.join("scene.blend");
    fs::write(&log_file, "log data").unwrap();
    fs::write(&dwg_file, "cad data").unwrap();
    fs::write(&psd_file, "psd data").unwrap();
    fs::write(&blend_file, "blend data").unwrap();

    atomic_write_json(
        &data_dir.join("forgotten_files.json"),
        &json!({
            "large_forgotten_files": [
                {
                    "path": log_file.to_string_lossy(),
                    "name": "old.log",
                    "mb": 120.0,
                    "age_days": 120
                },
                {
                    "path": dwg_file.to_string_lossy(),
                    "name": "blueprint.dwg",
                    "mb": 200.0,
                    "age_days": 400
                },
                {
                    "path": psd_file.to_string_lossy(),
                    "name": "poster.psd",
                    "mb": 150.0,
                    "age_days": 200
                },
                {
                    "path": blend_file.to_string_lossy(),
                    "name": "scene.blend",
                    "mb": 180.0,
                    "age_days": 250
                }
            ]
        }),
    )
    .unwrap();

    let plan = build_section_plan(
        &data_dir,
        "forgotten",
        "delete *.log *.dwg *.psd *.blend older than 90 days > 100 MB",
    );
    assert_eq!(plan["executable_count"].as_u64(), Some(1), "{plan}");
    assert_eq!(plan["blocked_protected_count"].as_u64(), Some(3));
    let items = plan["items"].as_array().expect("items array");
    assert_eq!(items.len(), 4);
    for item in items {
        let label = item["label"].as_str().unwrap_or("");
        if label == "old.log" {
            assert!(item["blocked_reason"].is_null());
        } else {
            assert_eq!(
                item["blocked_reason"].as_str(),
                Some("Protected Engineering/Creative Source Asset"),
                "Protected asset {} MUST be blocked even when explicitly matched",
                label
            );
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn validates_safe_merged_branch_deletion_rules() {
    let repo = r"D:\Projects\my-repo";
    assert!(validate_safe_branch_delete(repo, "feat/old-merged").is_ok());
    assert!(validate_safe_branch_delete(repo, "fix/issue-42").is_ok());

    // Primary branches strictly blocked
    assert!(validate_safe_branch_delete(repo, "main").is_err());
    assert!(validate_safe_branch_delete(repo, "MAIN").is_err());
    assert!(validate_safe_branch_delete(repo, "master").is_err());
    assert!(validate_safe_branch_delete(repo, "HEAD").is_err());

    // Flag injection (including -D / --force) strictly blocked
    assert!(validate_safe_branch_delete(repo, "-D").is_err());
    assert!(validate_safe_branch_delete(repo, "--force").is_err());
    assert!(validate_safe_branch_delete(repo, "-D feat/test").is_err());

    // Invalid ref characters & protected repo paths blocked
    assert!(validate_safe_branch_delete(repo, "feat..bad").is_err());
    assert!(validate_safe_branch_delete(repo, "").is_err());
    assert!(validate_safe_branch_delete(r"C:\Windows\System32", "feat/x").is_err());

    // Execution rejects main/master/-D without invoking force delete
    let res = execute_plan_items(vec![
        PlannedItem {
            id: "BR-MAIN".to_string(),
            kind: "git_branch_delete".to_string(),
            label: "repo (main)".to_string(),
            target: format!("{}||main", repo),
            size_mb: 0.0,
            reason: "test".to_string(),
            risk: "moderate".to_string(),
            category: "Git Branches".to_string(),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: None,
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        },
        PlannedItem {
            id: "BR-FORCE".to_string(),
            kind: "git_branch_delete".to_string(),
            label: "repo (-D)".to_string(),
            target: format!("{}||-D", repo),
            size_mb: 0.0,
            reason: "test".to_string(),
            risk: "moderate".to_string(),
            category: "Git Branches".to_string(),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: None,
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        },
    ]);
    assert_eq!(res["succeeded"].as_u64(), Some(0));
    assert_eq!(res["failed"].as_u64(), Some(2));
}

#[test]
fn run_cache_clean_on_non_allowlisted_dir_is_blocked() {
    let dir = env::temp_dir().join(format!(
        "atlas_non_allowlisted_cache_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let victim = dir.join("victim.tmp");
    fs::write(&victim, b"do not touch").unwrap();

    let res = execute_plan_items(vec![PlannedItem {
        id: "CAC-BAD".to_string(),
        kind: "run_cache_clean".to_string(),
        label: "Arbitrary folder".to_string(),
        target: dir.to_string_lossy().to_string(),
        size_mb: 0.01,
        reason: "forged".to_string(),
        risk: "safe".to_string(),
        category: "Temp & Caches".to_string(),
        excluded_by_rule: false,
        exists_live: true,
        blocked_reason: None,
        block_code: None,
        offending_path: None,
        remediation_hint: None,
        snapshot_size_bytes: None,
        snapshot_mtime_secs: None,
        duplicate_proof: None,
    }]);

    assert_eq!(res["succeeded"].as_u64(), Some(0));
    assert_eq!(res["failed"].as_u64(), Some(1));
    assert!(
        victim.exists(),
        "Non-allowlisted cache dir must not be touched"
    );
    let logs = res["logs"].as_array().unwrap();
    assert!(logs[0]["message"]
        .as_str()
        .unwrap_or("")
        .contains("allowlist"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn duplicate_group_validation_blocks_deleting_last_copy() {
    let dir = env::temp_dir().join(format!("atlas_dup_keep_one_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let copy1 = dir.join("copy1.tmp");
    let copy2 = dir.join("copy2.tmp");
    fs::write(&copy1, b"identical bytes").unwrap();
    fs::write(&copy2, b"identical bytes").unwrap();

    let digest = blake3::hash(b"identical bytes").to_hex();
    let group_id = &digest.as_str()[..16];
    atomic_write_json(
        &dir.join("duplicates.json"),
        &json!({
            "verified_groups": [{
                "hash_sha256": group_id,
                "files": [
                    { "name": "copy1.tmp", "path": copy1.to_string_lossy() },
                    { "name": "copy2.tmp", "path": copy2.to_string_lossy() }
                ]
            }]
        }),
    )
    .unwrap();

    let report = super::plan_types::load_json(&dir, "duplicates.json");
    let preview = |paths: &[String]| {
        let (mut plan, _) = build_recycle_plan_for_paths(paths);
        for item in &mut plan.items {
            item.blocked_reason = None;
        }
        super::duplicate_proof::attach_proofs(&mut plan.items, &report, Some(group_id), true);
        plan
    };
    let all = preview(&[
        copy1.to_string_lossy().to_string(),
        copy2.to_string_lossy().to_string(),
    ]);
    assert!(all.items.iter().all(|item| item
        .blocked_reason
        .as_deref()
        .is_some_and(|reason| reason.contains("last remaining copy"))));

    let one = preview(&[copy2.to_string_lossy().to_string()]);
    assert!(
        one.items[0].duplicate_proof.is_some(),
        "{:?}",
        one.items[0].blocked_reason
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn toctou_size_change_blocks_execution() {
    let dir = env::temp_dir().join(format!("atlas_toctou_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let f = dir.join("changing.tmp");
    fs::write(&f, b"initial").unwrap();
    let (stored, _) = build_recycle_plan_for_paths(&[f.to_string_lossy().to_string()]);
    assert_eq!(stored.items.len(), 1);

    // Mutate file after plan was created
    fs::write(&f, b"initial plus extra bytes").unwrap();

    let res = execute_plan_items(stored.items);
    assert_eq!(res["succeeded"].as_u64(), Some(0));
    assert_eq!(res["failed"].as_u64(), Some(1));
    assert!(f.exists(), "Modified file must not be deleted");
    assert!(res["logs"][0]["message"]
        .as_str()
        .unwrap_or("")
        .contains("changed"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn one_item_failure_does_not_abort_remaining_items_in_batch() {
    let dir = env::temp_dir().join(format!("atlas_batch_iso_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let good_file = dir.join("deletable.tmp");
    fs::write(&good_file, b"safe to recycle").unwrap();
    let (snap_sz, snap_mtime) = capture_live_snapshot(&good_file.to_string_lossy());

    let items = vec![
        // First item is guaranteed to fail (protected .rvt extension)
        PlannedItem {
            id: "ITEM-FAIL".to_string(),
            kind: "recycle_file".to_string(),
            label: "model.rvt".to_string(),
            target: dir.join("model.rvt").to_string_lossy().to_string(),
            size_mb: 1.0,
            reason: "fail first".to_string(),
            risk: "advanced".to_string(),
            category: "Test".to_string(),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: None,
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        },
        // Second item is a valid temp file that should still be recycled via COM IFileOperation
        PlannedItem {
            id: "ITEM-OK".to_string(),
            kind: "recycle_file".to_string(),
            label: "deletable.tmp".to_string(),
            target: good_file.to_string_lossy().to_string(),
            size_mb: 0.01,
            reason: "ok second".to_string(),
            risk: "safe".to_string(),
            category: "Test".to_string(),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: snap_sz,
            snapshot_mtime_secs: snap_mtime,
            duplicate_proof: None,
        },
    ];

    let data_dir = dir.join("data");
    let res = super::executor::execute_plan_items_with_journal(
        items,
        Some(&data_dir),
        None,
        None,
        &|_| {},
    );
    assert_eq!(res["failed"].as_u64(), Some(1), "{res}");
    assert_eq!(res["succeeded"].as_u64(), Some(1), "{res}");
    let receipts = data_dir.join("operation-receipts");
    assert_eq!(fs::read_dir(receipts.join("archive")).unwrap().count(), 1);
    assert_eq!(fs::read_dir(receipts.join("active")).unwrap().count(), 0);
    assert!(
        !good_file.exists(),
        "Second item must be recycled even though first item failed"
    );
    assert!(
        res["measured_freed_bytes"].is_u64(),
        "Response must include truthful measured_freed_bytes"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn plan_echoes_user_exclusions_and_classifies_risk_tiers() {
    let _bin = crate::safety::bin_fixture::capacity(1 << 40);
    assert_eq!(
        classify_path_risk(r"C:\Users\Dev\AppData\Local\Temp\a.tmp"),
        "safe"
    );
    assert_eq!(
        classify_path_risk(r"C:\Users\Dev\Downloads\setup.exe"),
        "advanced"
    );
    assert_eq!(
        classify_path_risk(r"C:\Users\Dev\.ollama\models\llama.gguf"),
        "advanced"
    );
    assert_eq!(
        classify_path_risk(r"D:\Workspace\Project\Intermediate\cache.bin"),
        "moderate"
    );

    let data_dir = env::temp_dir().join(format!(
        "atlas_action_exclusions_data_{}",
        std::process::id()
    ));
    let work_dir = env::temp_dir().join(format!(
        "atlas_action_exclusions_work_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&data_dir);
    let _ = fs::remove_dir_all(&work_dir);
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&work_dir).unwrap();

    let keep_file = work_dir.join("keep_me.bak");
    let tmp_file = work_dir.join("clean_me.tmp");
    fs::write(&keep_file, b"keep").unwrap();
    fs::write(&tmp_file, b"clean").unwrap();

    let settings = crate::settings::AtlasSettings {
        exclusions: vec!["*.bak".to_string()],
        ..Default::default()
    };
    crate::settings::save_settings(&data_dir, &settings).unwrap();

    let storage_json = json!({
        "largest_files": [
            { "name": "keep_me.bak", "path": keep_file.to_string_lossy(), "mb": 10.0 },
            { "name": "clean_me.tmp", "path": tmp_file.to_string_lossy(), "mb": 5.0 },
        ]
    });
    crate::paths::atomic_write_json(&data_dir.join("storage.json"), &storage_json).unwrap();

    let (_stored, resp) = build_section_plan_with_store(&data_dir, "storage", "clean");
    assert_eq!(resp["excluded_by_rules_count"].as_u64(), Some(1));
    let items = resp["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let bak_item = items.iter().find(|i| i["label"] == "keep_me.bak").unwrap();
    assert_eq!(bak_item["excluded_by_rule"], true);
    assert!(bak_item["blocked_reason"]
        .as_str()
        .unwrap()
        .contains("Excluded by user rule"));
    let tmp_item = items.iter().find(|i| i["label"] == "clean_me.tmp").unwrap();
    assert_eq!(tmp_item["risk"], "safe");
    assert!(tmp_item["blocked_reason"].is_null());

    let _ = fs::remove_dir_all(&data_dir);
    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn prompt_parser_enforces_word_boundaries_and_negations() {
    // Substring traps must NOT match AI models, mutation verbs, temp, or branches
    assert!(!super::prompt_parser::prompt_mentions_ai_models(
        "clean daily cache"
    ));
    assert!(!super::prompt_parser::prompt_mentions_ai_models(
        "clean email cache"
    ));
    assert!(!super::prompt_parser::prompt_mentions_ai_models(
        "clean container cache"
    ));
    assert!(!super::prompt_parser::prompt_mentions_ai_models(
        "clean failed downloads"
    ));
    assert!(super::prompt_parser::prompt_mentions_ai_models(
        "clean ai models"
    ));
    assert!(super::prompt_parser::prompt_mentions_ai_models(
        "clean ollama cache"
    ));

    assert!(!prompt_wants_mutation("don't delete files over 100 MB"));
    assert!(!prompt_wants_mutation("do not clean cache"));
    assert!(!prompt_wants_mutation("never remove old files"));
    assert!(!prompt_wants_mutation("keep files over 500 MB"));
    assert!(!prompt_wants_mutation("show silent logs"));
    assert!(!prompt_wants_mutation("find silver.zip"));
    assert!(!prompt_mentions_branches("show modal files"));
    assert!(!prompt_mentions_temp("show template files"));
    assert!(super::prompt_parser::parse_thresholds("don't delete files over 100 MB").is_err());
    assert!(super::prompt_parser::parse_thresholds("keep files > 200 MB").is_err());
}

#[test]
fn plan_store_enforces_single_use_take_valid_and_max_capacity() {
    let mut store = PlanStore::default();
    let dir = env::temp_dir().join(format!("atlas_plan_cap_{}", crate::journal::new_item_id()));
    fs::create_dir_all(&dir).unwrap();
    let ctx = crate::safety::SafetyContext::for_data_dir(Some(&dir));

    for i in 0..(MAX_STORED_PLANS + 10) {
        let plan = StoredPlan::new(
            format!("plan_{i:04}"),
            "recycle".to_string(),
            "test".to_string(),
            Vec::new(),
            &ctx,
        );
        store.insert(plan);
    }
    let last_id = format!("plan_{:04}", MAX_STORED_PLANS + 9);
    assert!(store.get_valid(&last_id).is_some());
    assert!(
        store.get_valid("plan_0000").is_none(),
        "oldest plan should be evicted"
    );

    // Atomic single-use consumption
    let taken = store.take_valid(&last_id).expect("first take succeeds");
    assert_eq!(taken.plan_id(), last_id);
    assert!(store.take_valid(&last_id).is_err(), "second take must fail");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn danger_mode_plan_requires_setting_random_challenge_and_executes_handle_verified() {
    let _bin = crate::safety::bin_fixture::capacity(1 << 40);
    let root = env::temp_dir().join(format!(
        "atlas_danger_test_{}",
        crate::journal::new_item_id()
    ));
    let data_dir = root.join("data");
    let target = root.join("ephemeral.tmp");
    fs::create_dir_all(&data_dir).unwrap();
    fs::write(&target, b"delete me permanently").unwrap();
    let target_str = target.to_string_lossy().to_string();

    // 1. Disabled by default -> plan and direct execution both refused
    assert!(build_danger_delete_plan(std::slice::from_ref(&target_str), &data_dir).is_err());
    let blocked_direct = permanent_delete_paths_with_journal(
        std::slice::from_ref(&target_str),
        &data_dir,
        None,
        None,
    );
    assert_eq!(blocked_direct["code"], "DANGER_MODE_DISABLED");
    assert!(target.exists());

    // 2. Enable Danger Mode explicitly in settings.json
    let settings = crate::settings::AtlasSettings {
        danger_mode_enabled: true,
        danger_mode_expires_at_unix: Some(
            crate::settings::current_unix_secs()
                .saturating_add(crate::settings::DANGER_MODE_TTL_SECS),
        ),
        ..Default::default()
    };
    crate::settings::save_settings(&data_dir, &settings).unwrap();

    // 3. Build two-step Danger Mode plan with CSPRNG challenge
    let (stored, body) = build_danger_delete_plan(std::slice::from_ref(&target_str), &data_dir)
        .expect("danger plan");
    let challenge = body["challenge_code"]
        .as_str()
        .expect("random challenge")
        .to_string();
    assert_eq!(body["danger_challenge"].as_str(), Some(challenge.as_str()));
    assert!(challenge.starts_with("DELETE-"));
    let item_ids = vec![stored.items[0].id.clone()];

    // Wrong challenge rejected
    assert_eq!(
        stored
            .approve_danger(stored.plan_id(), &item_ids, "DELETE-00000000", &data_dir)
            .err()
            .expect("wrong challenge should fail")
            .code,
        "INVALID_CONFIRMATION_PHRASE"
    );
    // Wrong route rejected
    assert_eq!(
        stored
            .approve(stored.plan_id(), &item_ids, PlanRoute::Recycle, &data_dir)
            .err()
            .expect("wrong route should fail")
            .code,
        "WRONG_ACTION_KIND"
    );

    // Correct challenge approves and executes cleanly via handle-based deletion
    let selection = stored
        .approve_danger(stored.plan_id(), &item_ids, &challenge, &data_dir)
        .expect("approve danger");
    let exec = execute_approved_danger_delete(selection, Some("unit test"));
    assert_eq!(exec["ok"], true, "{exec}");
    assert_eq!(exec["deleted_count"], 1);
    assert!(!target.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn progress_counts_rejected_items_without_recycling_changed_files() {
    let dir = env::temp_dir().join(crate::journal::new_item_id());
    fs::create_dir(&dir).unwrap();
    let paths: Vec<_> = (0..3)
        .map(|i| {
            dir.join(format!("item-{i}.tmp"))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    for p in &paths {
        fs::write(p, b"initial").unwrap();
    }
    let (plan, _) = build_recycle_plan_for_paths_with_data_dir(&paths, Some(&dir));
    let ids = plan.items.iter().map(|i| i.id.clone()).collect::<Vec<_>>();
    let selection = plan
        .approve(plan.plan_id(), &ids, PlanRoute::Recycle, &dir)
        .unwrap();
    for p in &paths {
        fs::write(p, b"changed contents").unwrap();
    }
    let events = std::cell::RefCell::new(Vec::new());
    let result = execute_approved_selection_with_progress(selection, &|event| {
        events.borrow_mut().push(event)
    });
    assert_eq!(result["succeeded"], 0);
    assert_eq!(result["failed"], 3);
    let events = events.into_inner();
    assert!(events
        .iter()
        .all(|p| p.total == 3 && p.processed <= p.checked && p.failed == p.processed));
    assert_eq!(
        events
            .iter()
            .map(|p| (p.checked, p.processed))
            .collect::<Vec<_>>(),
        [(1, 0), (2, 0), (3, 0), (3, 1), (3, 2), (3, 3)]
    );
    for p in paths {
        assert_eq!(fs::read(p).unwrap(), b"changed contents");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn repeated_and_concurrent_cleanup_requests_return_recorded_outcome_at_most_once() {
    let root = env::temp_dir().join(format!(
        "atlas_replay_e2e_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    let data_dir = root.join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let canonical_root = crate::safety::canonicalize_with_winapi(&root).unwrap();
    let file = canonical_root.join("idempotent_target.tmp");
    fs::write(&file, b"idempotent recycle payload").unwrap();
    let target_str = file.to_string_lossy().to_string();

    let (plan, _) = build_recycle_plan_for_paths_with_data_dir(
        std::slice::from_ref(&target_str),
        Some(&data_dir),
    );
    let plan_id = plan.plan_id().to_string();
    let item_ids = vec![plan.items[0].id.clone()];

    // Simulate two concurrent clients holding the same approved plan
    let sel1 = plan
        .approve(&plan_id, &item_ids, PlanRoute::Recycle, &data_dir)
        .expect("approve client 1");
    let sel2 = plan
        .approve(&plan_id, &item_ids, PlanRoute::Recycle, &data_dir)
        .expect("approve client 2");

    let t1 = std::thread::spawn(move || execute_approved_selection(sel1));
    let t2 = std::thread::spawn(move || execute_approved_selection(sel2));
    let r1 = t1.join().unwrap();
    let r2 = t2.join().unwrap();

    // Exactly one client performed the real execution (`replayed == false`) and the other replayed
    let non_replayed = [&r1, &r2].iter().filter(|r| r["replayed"] == false).count();
    let replayed = [&r1, &r2].iter().filter(|r| r["replayed"] == true).count();
    assert_eq!(non_replayed, 1, "r1={r1}, r2={r2}");
    assert_eq!(replayed, 1, "r1={r1}, r2={r2}");
    assert!(!file.exists(), "target file must be recycled once");

    // Read-only status query reports Completed
    let status = crate::journal::query_plan_operation_status(&data_dir, &plan_id)
        .expect("completed operation status");
    assert_eq!(status.state, OperationState::Completed);

    // Subsequent third request for the same plan returns exact recorded outcome with replayed=true
    let sel3 = plan
        .approve(&plan_id, &item_ids, PlanRoute::Recycle, &data_dir)
        .expect("approve client 3");
    let r3 = execute_approved_selection(sel3);
    assert_eq!(r3["replayed"], true, "r3={r3}");
    assert_eq!(r3["operation_state"], "completed");
    assert_eq!(r3["operation_id"], plan_id);
    assert_eq!(r3["succeeded"], 1);

    // Journal must contain at most ONE ok recycle record for this plan_id (at-most-once effect)
    let ok_records: Vec<_> = crate::journal::read_all_records(&data_dir)
        .into_iter()
        .filter(|rec| rec.plan_id.as_deref() == Some(plan_id.as_str()) && rec.result == "ok")
        .collect();
    assert_eq!(ok_records.len(), 1, "must record exactly one effect");

    // Restore file so Recycle Bin stays clean, then remove sandbox
    if let Some(sid) = r3["session_id"].as_str() {
        let _ = crate::journal::restore_items(&data_dir, Some(sid), None);
    }
    let _ = fs::remove_dir_all(&canonical_root);
}

use super::collect_system_bootstrap;
use super::git_dev::{detect_docker_and_wsl_vhdx, filter_safe_merged_branches};
use super::system::classify_mcp_agent_signature;
use std::env;
use std::fs;

#[test]
fn classifies_mcp_and_ai_agent_processes_accurately() {
    assert_eq!(
        classify_mcp_agent_signature(
            "node.exe",
            r"node.exe C:\Users\dev\node_modules\@modelcontextprotocol\server-filesystem\dist\index.js"
        ),
        Some("node.exe:index.js".to_string())
    );
    assert!(
        classify_mcp_agent_signature("uvx.exe", "uvx mcp-server-sqlite --db-path data.db")
            .is_some()
    );
    assert!(
        classify_mcp_agent_signature("python.exe", "python -m fastmcp run server.py").is_some()
    );
    assert!(
        classify_mcp_agent_signature("npx.exe", "npx -y @modelcontextprotocol/server-github")
            .is_some()
    );

    // Non-MCP processes or unrelated runtimes should NOT match
    assert_eq!(
        classify_mcp_agent_signature("node.exe", "node.exe vite --port 5173"),
        None
    );
    assert_eq!(
        classify_mcp_agent_signature("chrome.exe", "chrome.exe --mcp-flag"),
        None
    );
}

#[test]
fn filters_safe_merged_branches_excluding_primary_and_current() {
    let raw = "* main\n  master\n  HEAD\n  (HEAD detached at 1234abc)\n+ feat/in-worktree\n  feat/merged-one\n  fix/merged-two\n";
    let safe = filter_safe_merged_branches(raw, "main");
    assert_eq!(
        safe,
        vec!["feat/merged-one".to_string(), "fix/merged-two".to_string()]
    );
}

#[test]
fn detects_docker_and_wsl_vhdx_sizes_read_only() {
    let dir = env::temp_dir().join(format!("atlas_vhdx_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);

    let docker_disk = dir
        .join("Docker")
        .join("wsl")
        .join("disk")
        .join("docker_data.vhdx");
    let wsl_disk = dir
        .join("Packages")
        .join("CanonicalGroupLimited.Ubuntu_79rhkp1fndgsc")
        .join("LocalState")
        .join("ext4.vhdx");
    fs::create_dir_all(docker_disk.parent().unwrap()).unwrap();
    fs::create_dir_all(wsl_disk.parent().unwrap()).unwrap();
    fs::write(&docker_disk, vec![0u8; 4096]).unwrap();
    fs::write(&wsl_disk, vec![0u8; 8192]).unwrap();

    let (docker_list, wsl_list) = detect_docker_and_wsl_vhdx(&dir);
    assert!(docker_list.iter().any(|v| v["path"].as_str()
        == Some(docker_disk.to_string_lossy().as_ref())
        && v["size_bytes"].as_u64() == Some(4096)));
    assert!(wsl_list.iter().any(|v| v["path"].as_str()
        == Some(wsl_disk.to_string_lossy().as_ref())
        && v["size_bytes"].as_u64() == Some(8192)));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bootstrap_skips_tools_registry_in_simple_mode() {
    let dir = env::temp_dir().join(format!(
        "atlas_bootstrap_simple_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut logs = Vec::new();
    let logs_ref = std::cell::RefCell::new(&mut logs);
    collect_system_bootstrap(&dir, &|line| {
        logs_ref.borrow_mut().push(line);
    })
    .expect("simple mode bootstrap should succeed");

    assert!(
        !dir.join("tools.json").exists(),
        "tools.json should not be generated during Simple Mode bootstrap"
    );
    assert!(dir.join("summary.json").exists());
    assert!(dir.join("system_inventory.json").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sys16_defender_realtime_status_checks_policy_and_never_fabricates_enabled() {
    use super::software::evaluate_defender_realtime_status;

    // Neither key readable -> None (unknown), NEVER fabricated Some(true)
    assert_eq!(
        evaluate_defender_realtime_status(false, None, false, None),
        None
    );
    // Group Policy override disables RTP even if standard key is readable and 0
    assert_eq!(
        evaluate_defender_realtime_status(true, Some(0), true, Some(1)),
        Some(false)
    );
    // Standard key disables RTP
    assert_eq!(
        evaluate_defender_realtime_status(true, Some(1), false, None),
        Some(false)
    );
    // Standard key readable with value absent (default enabled) and policy absent -> Some(true)
    assert_eq!(
        evaluate_defender_realtime_status(true, None, false, None),
        Some(true)
    );
}

#[test]
fn minidump_dir_uses_system_root_and_system_telemetry_reports_real_fs_and_elevation() {
    use super::software::resolve_minidump_dir;
    use super::system::detect_drive_filesystem;

    assert_eq!(
        resolve_minidump_dir(Some(r"D:\WinOS"), None),
        std::path::PathBuf::from(r"D:\WinOS\Minidump")
    );
    assert_eq!(
        resolve_minidump_dir(None, Some(r"E:\Windows")),
        std::path::PathBuf::from(r"E:\Windows\Minidump")
    );
    assert_eq!(
        resolve_minidump_dir(None, None),
        std::path::PathBuf::from(r"C:\Windows\Minidump")
    );

    let disks = sysinfo::Disks::new_with_refreshed_list();
    let fs_c = detect_drive_filesystem(r"C:\", &disks);
    assert!(!fs_c.is_empty());

    let dir = env::temp_dir().join(format!(
        "atlas_telemetry_check_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    fs::create_dir_all(&dir).unwrap();
    collect_system_bootstrap(&dir, &|_| {}).expect("bootstrap");
    let inv: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join("system_inventory.json")).unwrap())
            .unwrap();
    assert_eq!(inv["is_admin"].as_bool(), Some(crate::mft::is_elevated()));
    let _ = fs::remove_dir_all(&dir);
}

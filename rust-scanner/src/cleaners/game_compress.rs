//! Per-game LZX compression discovery & safe execution (#124):
//! - Discovers installed games from Steam (`libraryfolders.vdf` + `appmanifest_*.acf`),
//!   Epic Games Launcher (`Manifests/*.item`), and Xbox (`<drive>:\XboxGames\*`).
//! - Strictly excludes `EasyAntiCheat`, `BattlEye`, `Riot Vanguard`, DirectStorage (`dstorage.dll`)
//!   directories, reparse points, cloud placeholders, virtual disks, and `ALREADY_COMPRESSED_EXTS`.

use super::{
    batch_paths_by_cmdline_budget, estimate_folder_entropy, file_allocated_bytes,
    is_cloud_placeholder_attr, is_virtual_disk_file, validate_compress_target, CompressionAlgo,
    EntropyEstimate, ALREADY_COMPRESSED_EXTS, COMPACT_MAX_CMDLINE_CHARS, COMPACT_TIMEOUT,
    CREATE_NO_WINDOW,
};
use crate::cleaners::{bytes_to_mb, decode_child_output};
use crate::journal::{self, JournalRecord};
use crate::platform::resolve_system32_exe;
use crate::safety::BlockReason;
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const ANTICHEAT_DIR_NAMES: &[&str] = &["easyanticheat", "battleye", "riot vanguard", "vanguard"];
const MAX_GAME_WALK_ENTRIES: usize = 200_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameLibraryEntry {
    pub id: String,
    pub launcher: String,
    pub name: String,
    pub install_dir: String,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub estimated_lzx_saved_bytes: u64,
    pub excluded_anticheat_dirs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entropy: Option<EntropyEstimate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameCompressResult {
    pub ok: bool,
    pub undo: bool,
    pub install_dir: String,
    pub command_preview: String,
    pub undo_command_preview: String,
    pub file_count: usize,
    pub allocated_before_bytes: u64,
    pub allocated_after_bytes: u64,
    pub measured_saved_bytes: u64,
    pub measured_saved_mb: f64,
    pub excluded_anticheat_dirs: Vec<String>,
    pub session_id: String,
    pub message: String,
}

fn is_anticheat_dir_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    ANTICHEAT_DIR_NAMES.iter().any(|ac| lower == *ac)
}

fn dir_contains_dstorage(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    for entry in rd.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case("dstorage.dll")
        {
            return true;
        }
    }
    false
}

/// Extracts Steam VDF quoted key-value pairs (handling both multi-line and single-line `{ "k" "v" }`).
fn parse_vdf_kvs(content: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut pending_key: Option<String> = None;
    let mut chars = content.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' | '}' => {
                // Structural brace resets any section key waiting for a value.
                pending_key = None;
            }
            '"' => {
                let mut val = String::new();
                let mut escaped = false;
                for c in chars.by_ref() {
                    if escaped {
                        val.push(c);
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '"' {
                        break;
                    } else {
                        val.push(c);
                    }
                }
                if let Some(k) = pending_key.take() {
                    pairs.push((k, val));
                } else {
                    pending_key = Some(val);
                }
            }
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    pairs
}

/// Pure parser for Steam `libraryfolders.vdf` returning normalized library root paths.
pub fn parse_steam_library_folders_vdf(content: &str) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for (k, v) in parse_vdf_kvs(content) {
        if k.eq_ignore_ascii_case("path") && !v.trim().is_empty() {
            let p = PathBuf::from(v.trim());
            if !roots.contains(&p) {
                roots.push(p);
            }
        }
    }
    roots
}

/// Pure parser for Steam `steamapps/appmanifest_*.acf` returning `(app_id, name, installdir, size_on_disk)`.
pub fn parse_steam_appmanifest_acf(content: &str) -> Option<(String, String, String, u64)> {
    let mut app_id = None;
    let mut name = None;
    let mut installdir = None;
    let mut size_on_disk = 0u64;
    for (k, v) in parse_vdf_kvs(content) {
        match k.to_ascii_lowercase().as_str() {
            "appid" => app_id = Some(v),
            "name" => name = Some(v),
            "installdir" => installdir = Some(v),
            "sizeondisk" => size_on_disk = v.trim().parse::<u64>().unwrap_or(0),
            _ => {}
        }
    }
    Some((app_id?, name?, installdir?, size_on_disk))
}

/// Pure parser for Epic Games Launcher `.item` JSON manifest.
pub fn parse_epic_manifest_json(content: &str) -> Option<(String, String, String, u64)> {
    let val: serde_json::Value = serde_json::from_str(content).ok()?;
    let id = val["AppName"].as_str()?.trim().to_string();
    let name = val["DisplayName"]
        .as_str()
        .unwrap_or(&id)
        .trim()
        .to_string();
    let install_dir = val["InstallLocation"].as_str()?.trim().to_string();
    let size = val["InstallSize"].as_u64().unwrap_or(0);
    if id.is_empty() || install_dir.is_empty() {
        return None;
    }
    Some((id, name, install_dir, size))
}

#[derive(Default)]
struct GameWalkStats {
    logical_bytes: u64,
    allocated_bytes: u64,
    estimated_saved_bytes: u64,
    excluded_anticheat_dirs: Vec<String>,
    eligible_files: Vec<PathBuf>,
}

fn walk_game_dir(root: &Path, collect_files: bool) -> GameWalkStats {
    let mut stats = GameWalkStats::default();
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0usize;

    while let Some(dir) = stack.pop() {
        if seen > MAX_GAME_WALK_ENTRIES {
            break;
        }
        if dir_contains_dstorage(&dir) {
            stats
                .excluded_anticheat_dirs
                .push(dir.to_string_lossy().to_string());
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen > MAX_GAME_WALK_ENTRIES {
                break;
            }
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            let attrs = meta.file_attributes();
            if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 || is_cloud_placeholder_attr(attrs) {
                continue;
            }
            if meta.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if is_anticheat_dir_name(&name) {
                    stats
                        .excluded_anticheat_dirs
                        .push(p.to_string_lossy().to_string());
                    continue;
                }
                stack.push(p);
                continue;
            }
            if is_virtual_disk_file(&p) {
                continue;
            }
            let lsz = meta.len();
            let asz = file_allocated_bytes(&p, lsz);
            stats.logical_bytes = stats.logical_bytes.saturating_add(lsz);
            stats.allocated_bytes = stats.allocated_bytes.saturating_add(asz);
            let ext = p
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if !ALREADY_COMPRESSED_EXTS.contains(&ext.as_str()) {
                if collect_files {
                    stats.eligible_files.push(p);
                }
                if lsz >= 4096 && asz >= lsz {
                    stats.estimated_saved_bytes =
                        stats.estimated_saved_bytes.saturating_add((lsz * 35) / 100);
                }
            }
        }
    }
    stats.excluded_anticheat_dirs.sort();
    stats.excluded_anticheat_dirs.dedup();
    stats
}

fn find_steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let candidates = [r"C:\Program Files (x86)\Steam", r"C:\Program Files\Steam"];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.join("steamapps").is_dir() {
            roots.push(p.clone());
            if let Ok(vdf) = fs::read_to_string(p.join("steamapps").join("libraryfolders.vdf")) {
                for lib in parse_steam_library_folders_vdf(&vdf) {
                    if lib.join("steamapps").is_dir() && !roots.contains(&lib) {
                        roots.push(lib);
                    }
                }
            }
        }
    }
    roots
}

/// Discovers Steam, Epic, and Xbox game installations with anti-cheat/DirectStorage exclusions.
pub fn discover_game_libraries() -> Vec<GameLibraryEntry> {
    let mut games = Vec::new();
    let mut seen_dirs = std::collections::HashSet::new();

    for root in find_steam_roots() {
        let steamapps = root.join("steamapps");
        let Ok(rd) = fs::read_dir(&steamapps) else {
            continue;
        };
        for entry in rd.flatten() {
            let fname = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !fname.starts_with("appmanifest_") || !fname.ends_with(".acf") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let Some((app_id, name, installdir, manifest_size)) = parse_steam_appmanifest_acf(&raw)
            else {
                continue;
            };
            let dir = steamapps.join("common").join(installdir);
            if !dir.is_dir() {
                continue;
            }
            let key = dir.to_string_lossy().to_ascii_lowercase();
            if !seen_dirs.insert(key) {
                continue;
            }
            let stats = walk_game_dir(&dir, false);
            games.push(GameLibraryEntry {
                id: format!("steam:{app_id}"),
                launcher: "Steam".to_string(),
                name,
                install_dir: dir.to_string_lossy().to_string(),
                logical_bytes: stats.logical_bytes.max(manifest_size),
                allocated_bytes: stats.allocated_bytes,
                estimated_lzx_saved_bytes: stats.estimated_saved_bytes,
                excluded_anticheat_dirs: stats.excluded_anticheat_dirs,
                entropy: Some(estimate_folder_entropy(&dir)),
            });
        }
    }

    let epic_dir = PathBuf::from(r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests");
    if let Ok(rd) = fs::read_dir(&epic_dir) {
        for entry in rd.flatten() {
            if entry.path().extension().and_then(|e| e.to_str()) != Some("item") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let Some((app_id, name, install_dir, manifest_size)) = parse_epic_manifest_json(&raw)
            else {
                continue;
            };
            let dir = PathBuf::from(&install_dir);
            if !dir.is_dir() {
                continue;
            }
            let key = dir.to_string_lossy().to_ascii_lowercase();
            if !seen_dirs.insert(key) {
                continue;
            }
            let stats = walk_game_dir(&dir, false);
            games.push(GameLibraryEntry {
                id: format!("epic:{app_id}"),
                launcher: "Epic".to_string(),
                name,
                install_dir,
                logical_bytes: stats.logical_bytes.max(manifest_size),
                allocated_bytes: stats.allocated_bytes,
                estimated_lzx_saved_bytes: stats.estimated_saved_bytes,
                excluded_anticheat_dirs: stats.excluded_anticheat_dirs,
                entropy: Some(estimate_folder_entropy(&dir)),
            });
        }
    }

    for letter in b'C'..=b'Z' {
        let xbox_root = PathBuf::from(format!("{}:\\XboxGames", letter as char));
        let Ok(rd) = fs::read_dir(&xbox_root) else {
            continue;
        };
        for entry in rd.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let key = dir.to_string_lossy().to_ascii_lowercase();
            if !seen_dirs.insert(key) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let stats = walk_game_dir(&dir, false);
            games.push(GameLibraryEntry {
                id: format!("xbox:{name}"),
                launcher: "Xbox".to_string(),
                name,
                install_dir: dir.to_string_lossy().to_string(),
                logical_bytes: stats.logical_bytes,
                allocated_bytes: stats.allocated_bytes,
                estimated_lzx_saved_bytes: stats.estimated_saved_bytes,
                excluded_anticheat_dirs: stats.excluded_anticheat_dirs,
                entropy: Some(estimate_folder_entropy(&dir)),
            });
        }
    }

    games.sort_by_key(|g| std::cmp::Reverse(g.logical_bytes));
    games
}

pub fn format_game_compress_command(dir: &Path) -> String {
    format_game_compress_command_with_algo(dir, CompressionAlgo::Lzx)
}

pub fn format_game_compress_command_with_algo(dir: &Path, algo: CompressionAlgo) -> String {
    format!(
        "compact.exe /C /S:\"{}\" /EXE:{} /I /Q",
        dir.display(),
        algo.as_cli_flag()
    )
}

pub fn format_game_undo_command(dir: &Path) -> String {
    format!("compact.exe /U /S:\"{}\" /I /Q", dir.display())
}

pub fn compress_or_undo_game(
    install_dir: &Path,
    undo: bool,
    confirmed: bool,
    data_dir: Option<&Path>,
) -> Result<GameCompressResult, BlockReason> {
    compress_or_undo_game_with_algo(install_dir, undo, confirmed, data_dir, CompressionAlgo::Lzx)
}

/// Compresses or decompresses a game directory using the requested `CompressionAlgo`
/// (`XPRESS4K`, `XPRESS8K`, `XPRESS16K`, or `LZX`), preserving all anti-cheat/DirectStorage exclusions.
pub fn compress_or_undo_game_with_algo(
    install_dir: &Path,
    undo: bool,
    confirmed: bool,
    data_dir: Option<&Path>,
    algo: CompressionAlgo,
) -> Result<GameCompressResult, BlockReason> {
    if !confirmed {
        return Err(BlockReason::new(
            "confirmation_required",
            "Explicit confirmation (confirmed: true) is required for game compression",
        ));
    }
    let (canonical, _vol, _fs) = validate_compress_target(install_dir, data_dir)?;
    let cmd_preview = format_game_compress_command_with_algo(&canonical, algo);
    let undo_preview = format_game_undo_command(&canonical);
    let session_id = journal::new_session_id();

    let before = walk_game_dir(&canonical, true);
    let allocated_before = before.allocated_bytes;
    let file_count = before.eligible_files.len();
    let excluded = before.excluded_anticheat_dirs.clone();

    if before.eligible_files.is_empty() {
        return Ok(GameCompressResult {
            ok: true,
            undo,
            install_dir: canonical.to_string_lossy().to_string(),
            command_preview: cmd_preview,
            undo_command_preview: undo_preview,
            file_count: 0,
            allocated_before_bytes: allocated_before,
            allocated_after_bytes: allocated_before,
            measured_saved_bytes: 0,
            measured_saved_mb: 0.0,
            excluded_anticheat_dirs: excluded,
            session_id,
            message: "No eligible non-excluded files to process".to_string(),
        });
    }

    let compact_exe = resolve_system32_exe("compact.exe");
    let exe_flag = format!("/EXE:{}", algo.as_cli_flag());
    for chunk in batch_paths_by_cmdline_budget(&before.eligible_files, COMPACT_MAX_CMDLINE_CHARS) {
        let mut cmd = Command::new(&compact_exe);
        if undo {
            cmd.args(["/U", "/I", "/Q"]);
        } else {
            cmd.args(["/C", &exe_flag, "/I", "/Q"]);
        }
        cmd.args(chunk).creation_flags(CREATE_NO_WINDOW);
        let out = crate::project_guard::run_command_with_timeout(&mut cmd, COMPACT_TIMEOUT)
            .ok_or_else(|| {
                BlockReason::new(
                    "compact_timeout",
                    "compact.exe timed out or failed to spawn",
                )
            })?;
        if !out.status.success() {
            let err = decode_child_output(&out.stderr).trim().to_string();
            return Ok(GameCompressResult {
                ok: false,
                undo,
                install_dir: canonical.to_string_lossy().to_string(),
                command_preview: cmd_preview,
                undo_command_preview: undo_preview,
                file_count,
                allocated_before_bytes: allocated_before,
                allocated_after_bytes: allocated_before,
                measured_saved_bytes: 0,
                measured_saved_mb: 0.0,
                excluded_anticheat_dirs: excluded,
                session_id,
                message: format!("compact.exe failed: {err}"),
            });
        }
    }

    let after = walk_game_dir(&canonical, false);
    let allocated_after = after.allocated_bytes;
    let measured_saved = if undo {
        0
    } else {
        allocated_before.saturating_sub(allocated_after)
    };

    if let Some(dd) = data_dir {
        let _ = journal::append_record(
            dd,
            &JournalRecord {
                item_id: journal::new_item_id(),
                session_id: session_id.clone(),
                timestamp: journal::now_rfc3339(),
                action_kind: if undo {
                    "decompress_game".to_string()
                } else {
                    "compress_game".to_string()
                },
                original_path: canonical.to_string_lossy().to_string(),
                size: measured_saved,
                mtime: None,
                plan_id: None,
                result: "ok".to_string(),
                error: None,
                restored_path: None,
                restored_item_id: None,
            },
        );
    }

    Ok(GameCompressResult {
        ok: true,
        undo,
        install_dir: canonical.to_string_lossy().to_string(),
        command_preview: cmd_preview,
        undo_command_preview: undo_preview,
        file_count,
        allocated_before_bytes: allocated_before,
        allocated_after_bytes: allocated_after,
        measured_saved_bytes: measured_saved,
        measured_saved_mb: bytes_to_mb(measured_saved),
        excluded_anticheat_dirs: excluded,
        session_id,
        message: if undo {
            "Game folder decompressed successfully".to_string()
        } else {
            format!(
                "Game folder compressed with LZX (saved {:.2} MB)",
                bytes_to_mb(measured_saved)
            )
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steam_and_epic_manifests() {
        let vdf = r#"
        "libraryfolders"
        {
            "0" { "path" "C:\\Program Files (x86)\\Steam" }
            "1" { "path" "D:\\SteamLibrary" }
        }
        "#;
        let libs = parse_steam_library_folders_vdf(vdf);
        assert_eq!(libs.len(), 2);
        assert_eq!(libs[1], PathBuf::from(r"D:\SteamLibrary"));

        let acf = r#"
        "AppState"
        {
            "appid" "1091500"
            "name" "Cyberpunk 2077"
            "installdir" "Cyberpunk 2077"
            "SizeOnDisk" "75000000000"
        }
        "#;
        let (id, name, dir, sz) = parse_steam_appmanifest_acf(acf).unwrap();
        assert_eq!(id, "1091500");
        assert_eq!(name, "Cyberpunk 2077");
        assert_eq!(dir, "Cyberpunk 2077");
        assert_eq!(sz, 75_000_000_000);

        let epic = r#"{"AppName":"abc123","DisplayName":"Alan Wake 2","InstallLocation":"E:\\Games\\AW2","InstallSize":90000}"#;
        let (eid, ename, edir, esz) = parse_epic_manifest_json(epic).unwrap();
        assert_eq!(eid, "abc123");
        assert_eq!(ename, "Alan Wake 2");
        assert_eq!(edir, r"E:\Games\AW2");
        assert_eq!(esz, 90_000);
    }

    #[test]
    fn excludes_anticheat_and_directstorage_dirs_and_formats_undo_command() {
        let root = std::env::temp_dir().join(format!(
            "atlas_p3_game_{}_{}",
            std::process::id(),
            journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&root);
        let eac = root.join("EasyAntiCheat");
        let be = root.join("BattlEye");
        let rv = root.join("Riot Vanguard");
        let ds = root.join("DirectStorageBin");
        let assets = root.join("Assets");
        for d in [&eac, &be, &rv, &ds, &assets] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(eac.join("eac.bin"), vec![1u8; 8192]).unwrap();
        fs::write(be.join("be.bin"), vec![1u8; 8192]).unwrap();
        fs::write(rv.join("vgk.sys"), vec![1u8; 8192]).unwrap();
        fs::write(ds.join("dstorage.dll"), vec![1u8; 8192]).unwrap();
        fs::write(ds.join("game_data.bin"), vec![1u8; 8192]).unwrap();
        fs::write(assets.join("textures.dat"), vec![2u8; 8192]).unwrap();
        fs::write(assets.join("movie.mp4"), vec![3u8; 8192]).unwrap();

        let stats = walk_game_dir(&root, true);
        assert_eq!(stats.eligible_files.len(), 1);
        assert!(stats.eligible_files[0].ends_with("textures.dat"));
        assert_eq!(stats.excluded_anticheat_dirs.len(), 4);

        let undo_cmd = format_game_undo_command(&root);
        assert!(undo_cmd.starts_with("compact.exe /U /S:\""));

        let x16 = format_game_compress_command_with_algo(&root, CompressionAlgo::Xpress16k);
        assert!(x16.contains("/EXE:XPRESS16K"));

        let _ = fs::remove_dir_all(&root);
    }
}

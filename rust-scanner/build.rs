use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

// Avoid canonicalizing parent directories that restricted Windows volumes may hide.
fn collect(root: &Path, dir: &Path, files: &mut Vec<String>) -> io::Result<()> {
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(io::Error::other("invalid dashboard directory"));
    }
    for item in fs::read_dir(dir)? {
        let entry = item?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect(root, &path, files)?;
        } else if kind.is_file() {
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .ok_or_else(|| io::Error::other("invalid dashboard filename"))?;
            if entry.metadata()?.len() == 0 || name.contains(['\r', '\n']) {
                return Err(io::Error::other("empty or invalid dashboard asset"));
            }
            files.push(name.replace('\\', "/"));
        } else {
            return Err(io::Error::other(
                "unexpected dashboard link or special file",
            ));
        }
    }
    Ok(())
}

fn assets() -> io::Result<String> {
    let root = Path::new("../dashboard/dist");
    let mut files = Vec::new();
    collect(root, root, &mut files)?;
    files.sort();
    let index = fs::read_to_string(root.join("index.html"))?;
    let mut script = false;
    for url in index.split('"').filter(|s| s.starts_with("/assets/")) {
        if !files.iter().any(|name| name == &url[1..]) {
            return Err(io::Error::other(format!("missing {url}")));
        }
        script |= url.ends_with(".js");
    }
    if !script {
        return Err(io::Error::other("no bundled entry script"));
    }
    let mut table =
        String::from("fn dashboard_asset(name: &str) -> Option<&'static [u8]> {\nmatch name {\n");
    for name in files {
        let suffix = format!("/../dashboard/dist/{name}");
        table.push_str(&format!("{name:?} => Some(include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {suffix:?}))),\n"));
    }
    table.push_str("_ => None,\n}\n}\n");
    Ok(table)
}

fn find_windows_kits_rc(arch: &str) -> Option<PathBuf> {
    let kit_arch = match arch {
        "x86_64" => "x64",
        "x86" => "x86",
        "aarch64" => "arm64",
        _ => "x64",
    };
    let mut roots: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Ok(base) = env::var(var) {
            if !base.trim().is_empty() {
                roots.push(PathBuf::from(base).join(r"Windows Kits\10\bin"));
            }
        }
    }
    let mut versions: Vec<PathBuf> = Vec::new();
    for root in roots {
        if let Ok(rd) = fs::read_dir(&root) {
            for entry in rd.flatten() {
                let p = entry.path().join(kit_arch).join("rc.exe");
                if p.is_file() {
                    versions.push(p);
                }
            }
        }
        let direct = root.join(kit_arch).join("rc.exe");
        if direct.is_file() {
            versions.push(direct);
        }
    }
    versions.sort();
    versions.pop()
}

fn parse_win_version_quad(pkg_version: &str) -> (u16, u16, u16, u16) {
    let core = pkg_version.split(['-', '+']).next().unwrap_or(pkg_version);
    let mut parts = core.split('.');
    let major = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let minor = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let build = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    (major, minor, patch, build)
}

fn generate_windows_rc(out_dir: &Path, pkg_version: &str) -> io::Result<PathBuf> {
    let (major, minor, patch, build) = parse_win_version_quad(pkg_version);
    let ver_commas = format!("{major},{minor},{patch},{build}");
    let ver_dots = format!("{major}.{minor}.{patch}.{build}");
    let rc_content = format!(
        r#"1 ICON "atlas.ico"
1 24 "atlas.manifest"

1 VERSIONINFO
FILEVERSION {ver_commas}
PRODUCTVERSION {ver_commas}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "ATLAS Storage Guardian"
            VALUE "FileDescription", "ATLAS Storage Guardian"
            VALUE "FileVersion", "{ver_dots}"
            VALUE "InternalName", "atlas"
            VALUE "OriginalFilename", "atlas.exe"
            VALUE "ProductName", "ATLAS Storage Guardian"
            VALUE "ProductVersion", "{pkg_version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );
    let generated_rc = out_dir.join("atlas.rc");
    fs::write(&generated_rc, rc_content)?;
    Ok(generated_rc)
}

fn compile_windows_resources(out_dir: &Path) {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/atlas.rc");
    println!("cargo:rerun-if-changed=assets/atlas.ico");
    println!("cargo:rerun-if-changed=assets/atlas.manifest");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    let assets_dir = Path::new("assets");
    if !assets_dir.join("atlas.ico").is_file() || !assets_dir.join("atlas.manifest").is_file() {
        println!(
            "cargo:warning=Missing assets/atlas.ico or assets/atlas.manifest; Windows PE resources will not be embedded."
        );
        return;
    }

    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let rc_path = match generate_windows_rc(out_dir, &pkg_version) {
        Ok(p) => p,
        Err(e) => {
            println!("cargo:warning=Failed to generate Windows resource script in OUT_DIR: {e}");
            return;
        }
    };

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "x86_64".to_string());

    if target_env == "msvc" {
        let res_out = out_dir.join("atlas_resources.res");
        let mut candidates: Vec<PathBuf> = vec![PathBuf::from("rc.exe"), PathBuf::from("llvm-rc")];
        if let Some(sdk_rc) = find_windows_kits_rc(&target_arch) {
            candidates.insert(0, sdk_rc);
        }
        for tool in candidates {
            let status = Command::new(&tool)
                .arg("/nologo")
                .arg("/i")
                .arg(assets_dir)
                .arg("/fo")
                .arg(&res_out)
                .arg(&rc_path)
                .status();
            if let Ok(st) = status {
                if st.success() && res_out.is_file() {
                    println!("cargo:rustc-link-arg-bins={}", res_out.display());
                    return;
                }
            }
        }
        println!(
            "cargo:warning=Windows PE resource compilation failed (tried Windows Kits rc.exe, rc.exe, llvm-rc); built binary will lack embedded icon, version info, and longPathAware/PerMonitorV2 manifest."
        );
    } else {
        let obj_out = out_dir.join("atlas_resources.o");
        for tool in ["windres", "x86_64-w64-mingw32-windres", "llvm-windres"] {
            let status = Command::new(tool)
                .arg("-I")
                .arg(assets_dir)
                .arg("-i")
                .arg(&rc_path)
                .arg("-o")
                .arg(&obj_out)
                .status();
            if let Ok(st) = status {
                if st.success() && obj_out.is_file() {
                    println!("cargo:rustc-link-arg-bins={}", obj_out.display());
                    return;
                }
            }
        }
        println!(
            "cargo:warning=Windows PE resource compilation failed (tried windres, x86_64-w64-mingw32-windres, llvm-windres); built binary will lack embedded icon, version info, and longPathAware/PerMonitorV2 manifest."
        );
    }
}

fn main() {
    println!("cargo:rerun-if-changed=../dashboard/dist");
    let out = env::var_os("OUT_DIR").unwrap();
    let out_path = Path::new(&out);
    // Only the no-default-features library test harness omits this module.
    let table = assets().unwrap_or_else(|e| {
        let error = format!("Rebuild dashboard/dist with npm run build before packaging ATLAS ({e})");
        format!("compile_error!({error:?});\nfn dashboard_asset(_: &str) -> Option<&'static [u8]> {{ None }}\n")
    });
    fs::write(out_path.join("dashboard_assets.rs"), table).unwrap();
    compile_windows_resources(out_path);
}

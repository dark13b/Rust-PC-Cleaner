use std::{env, fs, io, path::Path};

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

fn main() {
    println!("cargo:rerun-if-changed=../dashboard/dist");
    let out = env::var_os("OUT_DIR").unwrap();
    // Only the no-default-features library test harness omits this module.
    let table = assets().unwrap_or_else(|e| {
        let error = format!("Rebuild dashboard/dist with npm run build before packaging ATLAS ({e})");
        format!("compile_error!({error:?});\nfn dashboard_asset(_: &str) -> Option<&'static [u8]> {{ None }}\n")
    });
    fs::write(Path::new(&out).join("dashboard_assets.rs"), table).unwrap();
}

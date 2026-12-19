pub(super) fn file_category(ext: &str) -> &'static str {
    match ext {
        ".dwg" | ".dxf" | ".rvt" | ".rfa" | ".rte" | ".ifc" | ".edb" | ".f2k" | ".db1" | ".rtd"
        | ".s2k" | ".e2k" | ".nwd" | ".nwc" | ".skp" | ".3dm" | ".step" | ".stp" | ".iges"
        | ".dgn" => "Engineering & CAD/BIM",
        ".blend" | ".uproject" | ".uasset" | ".umap" | ".psd" | ".psb" | ".ai" | ".indd"
        | ".prproj" | ".aep" | ".drp" | ".fig" | ".xd" | ".c4d" | ".max" | ".fbx" | ".obj"
        | ".glb" | ".gltf" | ".usd" | ".usdz" | ".spp" => "3D, Game & Creative Source",
        ".safetensors" | ".gguf" | ".ggml" | ".ckpt" | ".pt" | ".pth" | ".onnx" | ".h5"
        | ".mlmodel" => "AI Models & Weights",
        ".mp4" | ".mkv" | ".mov" | ".avi" | ".webm" | ".wmv" | ".flv" | ".m4v" | ".m2ts" => {
            "Videos"
        }
        ".jpg" | ".jpeg" | ".png" | ".gif" | ".webp" | ".bmp" | ".tiff" | ".tif" | ".svg"
        | ".ico" | ".heic" | ".raw" | ".cr2" | ".nef" | ".dng" | ".exr" | ".hdr" => "Images",
        ".mp3" | ".wav" | ".flac" | ".aac" | ".ogg" | ".m4a" | ".wma" | ".opus" => "Audio",
        ".pdf" | ".docx" | ".doc" | ".xlsx" | ".xls" | ".pptx" | ".ppt" | ".txt" | ".md"
        | ".rtf" | ".csv" | ".odt" | ".epub" | ".tex" => "Documents & Academic",
        ".zip" | ".rar" | ".7z" | ".tar" | ".gz" | ".bz2" | ".xz" | ".iso" | ".img" | ".vhd"
        | ".vhdx" | ".vmdk" | ".ova" | ".wim" | ".esd" | ".cab" => "Archives & Disk Images",
        ".exe" | ".msi" | ".msix" | ".appx" | ".msp" => "Installers & Executables",
        ".py" | ".js" | ".ts" | ".tsx" | ".jsx" | ".c" | ".cpp" | ".h" | ".hpp" | ".cs"
        | ".java" | ".go" | ".rs" | ".rb" | ".php" | ".html" | ".css" | ".scss" | ".json"
        | ".yaml" | ".yml" | ".toml" | ".xml" | ".sql" | ".sh" | ".ps1" | ".ipynb" => {
            "Code & Config"
        }
        ".log" | ".dmp" | ".mdmp" | ".tmp" | ".temp" | ".bak" | ".old" | ".etl" | ".crdownload"
        | ".part" => "Logs, Dumps & Temp",
        ".pak" | ".ucas" | ".utoc" | ".vpk" | ".bsa" | ".ba2" | ".rpf" => "Game & Engine Data",
        _ => "Other",
    }
}

pub(super) fn pro_tool_name(ext: &str) -> Option<&'static str> {
    Some(match ext {
        ".dwg" => "AutoCAD Drawing",
        ".dxf" => "CAD Exchange (DXF)",
        ".rvt" => "Revit BIM Model",
        ".rfa" => "Revit Family",
        ".ifc" => "OpenBIM (IFC)",
        ".edb" => "ETABS Structural Model",
        ".f2k" => "CSI SAFE Model",
        ".s2k" => "SAP2000 Model",
        ".e2k" => "ETABS Text Model",
        ".db1" => "Tekla Structures Model",
        ".rtd" => "Autodesk Robot Model",
        ".nwd" => "Navisworks Model",
        ".skp" => "SketchUp Model",
        ".3dm" => "Rhino 3D Model",
        ".blend" => "Blender Project",
        ".uproject" => "Unreal Engine Project",
        ".psd" => "Adobe Photoshop",
        ".ai" => "Adobe Illustrator",
        ".prproj" => "Adobe Premiere Pro",
        ".aep" => "Adobe After Effects",
        ".drp" => "DaVinci Resolve Project",
        ".fig" => "Figma Design Export",
        ".max" => "3ds Max Project",
        ".c4d" => "Cinema 4D Project",
        _ => return None,
    })
}

pub(super) fn is_system_path(plower: &str) -> bool {
    static SYS_PREFIXES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let prefixes = SYS_PREFIXES.get_or_init(|| {
        let mut out = vec![
            "c:\\windows\\".to_string(),
            "c:\\program files\\".to_string(),
            "c:\\program files (x86)\\".to_string(),
            "c:\\programdata\\".to_string(),
        ];
        for var in [
            "SystemRoot",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramData",
        ] {
            if let Ok(val) = std::env::var(var) {
                let mut norm = val.trim().replace('/', "\\").to_lowercase();
                if !norm.is_empty() {
                    if !norm.ends_with('\\') {
                        norm.push('\\');
                    }
                    if !out.contains(&norm) {
                        out.push(norm);
                    }
                }
            }
        }
        out
    });
    if prefixes.iter().any(|p| plower.starts_with(p)) {
        return true;
    }
    // Drive-agnostic system directories on any volume (`X:\System Volume Information\`, `X:\Recovery\`, `X:\Boot\`, `X:\EFI\`)
    let bytes = plower.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        let rest = &plower[3..];
        if rest.starts_with("system volume information\\")
            || rest.starts_with("recovery\\")
            || rest.starts_with("boot\\")
            || rest.starts_with("efi\\")
        {
            return true;
        }
    }
    false
}

pub(super) fn is_recycle_bin(plower: &str) -> bool {
    plower.contains("\\$recycle.bin\\") || plower.ends_with("\\$recycle.bin")
}

pub(super) fn classify_special(plower: &str, ext: &str) -> Option<&'static str> {
    if is_recycle_bin(plower) {
        return Some("Recycle Bin");
    }
    if plower.contains("\\appdata\\local\\temp\\") || plower.starts_with("c:\\windows\\temp\\") {
        return Some("Temporary Storage");
    }
    if plower.contains("\\downloads\\") {
        return Some("Downloads");
    }
    if plower.contains("\\node_modules\\") {
        return Some("node_modules");
    }
    if plower.contains("\\.venv\\")
        || plower.contains("\\venv\\")
        || plower.contains("\\conda\\envs\\")
        || plower.contains("\\anaconda3\\envs\\")
    {
        return Some("Python / Conda Environments");
    }
    if plower.contains("\\target\\debug\\") || plower.contains("\\target\\release\\") {
        return Some("Rust target/ Build Artifacts");
    }
    if plower.contains("\\npm-cache\\")
        || plower.contains("\\pnpm\\store\\")
        || plower.contains("\\yarn\\cache\\")
        || plower.contains("\\pip\\cache\\")
        || plower.contains("\\uv\\cache\\")
        || plower.contains("\\.cargo\\registry\\")
        || plower.contains("\\.nuget\\packages\\")
        || plower.contains("\\.bun\\install\\cache\\")
    {
        return Some("Package Manager Caches");
    }
    if plower.contains("\\huggingface\\")
        || plower.contains("\\.ollama\\")
        || plower.contains("\\.cache\\torch\\")
        || plower.contains("\\lm-studio\\models\\")
        || plower.contains("\\comfyui\\models\\")
    {
        return Some("AI Models & Caches");
    }
    if (plower.contains("\\docker\\") || plower.contains("ext4.vhdx"))
        && matches!(ext, ".vhdx" | ".vhd" | ".raw" | ".img")
    {
        return Some("Docker & WSL Virtual Disks");
    }
    if plower.contains("\\dxcache\\")
        || plower.contains("\\glcache\\")
        || plower.contains("\\shadercache\\")
    {
        return Some("Shader Caches");
    }
    if plower.contains("\\steamapps\\")
        || plower.contains("\\epic games\\")
        || plower.contains("\\riot games\\")
        || plower.contains("\\xboxgames\\")
    {
        return Some("Game Installations");
    }
    if plower.starts_with("c:\\windows\\softwaredistribution\\")
        || plower.starts_with("c:\\windows\\installer\\")
    {
        return Some("Windows Update & Installer Cache");
    }
    if plower.contains("\\minidump\\")
        || plower.contains("\\crashdumps\\")
        || matches!(ext, ".dmp" | ".mdmp")
    {
        return Some("Crash Dumps");
    }
    if plower.contains("\\appdata\\local\\")
        && (plower.contains("\\cache\\")
            || plower.contains("\\caches\\")
            || plower.contains("\\code cache\\")
            || plower.contains("\\gpucache\\"))
    {
        return Some("Application Caches");
    }
    if matches!(ext, ".iso" | ".wim" | ".esd" | ".vmdk" | ".ova") {
        return Some("ISO & VM Images");
    }
    None
}

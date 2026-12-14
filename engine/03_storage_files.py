"""ATLAS Audit Engine — Module 03: Deep Storage, File Intelligence, Duplicates, Forgotten & Engineering Assets"""
import hashlib
import heapq
import json
import os
import re
import stat
import time
from collections import defaultdict
from datetime import datetime, timezone
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent.parent
DATA_DIR = BASE_DIR / "data"
DATA_DIR.mkdir(parents=True, exist_ok=True)

# Windows file attribute flags (safe non-cloud, non-reparse scanning)
FILE_ATTRIBUTE_HIDDEN = 0x2
FILE_ATTRIBUTE_SYSTEM = 0x4
FILE_ATTRIBUTE_REPARSE_POINT = 0x400
FILE_ATTRIBUTE_OFFLINE = 0x1000
FILE_ATTRIBUTE_RECALL_ON_OPEN = 0x40000
FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS = 0x400000
CLOUD_FLAGS = FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS

EXT_CATEGORIES = {
    "Engineering & CAD/BIM": {
        ".dwg", ".dxf", ".rvt", ".rfa", ".rte", ".ifc", ".edb", ".f2k", ".db1", ".rtd",
        ".s2k", ".$2k", ".e2k", ".nwd", ".nwc", ".nwf", ".skp", ".3dm", ".step", ".stp",
        ".iges", ".igs", ".sat", ".dwf", ".dwfx", ".dgn", ".civil3d", ".tekla", ".xsr",
    },
    "3D, Game & Creative Source": {
        ".blend", ".uproject", ".uasset", ".umap", ".psd", ".psb", ".ai", ".indd",
        ".prproj", ".aep", ".drp", ".fig", ".xd", ".c4d", ".max", ".ma", ".mb",
        ".fbx", ".obj", ".glb", ".gltf", ".usd", ".usda", ".usdc", ".usdz", ".spp", ".sbsar",
    },
    "AI Models & Weights": {
        ".safetensors", ".gguf", ".ggml", ".ckpt", ".pt", ".pth", ".onnx", ".bin", ".h5", ".pb", ".mlmodel",
    },
    "Videos": {".mp4", ".mkv", ".mov", ".avi", ".webm", ".wmv", ".flv", ".m4v", ".ts", ".m2ts"},
    "Images": {".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp", ".tiff", ".tif", ".svg", ".ico", ".heic", ".raw", ".cr2", ".nef", ".dng", ".exr", ".hdr"},
    "Audio": {".mp3", ".wav", ".flac", ".aac", ".ogg", ".m4a", ".wma", ".opus"},
    "Documents & Academic": {".pdf", ".docx", ".doc", ".xlsx", ".xls", ".pptx", ".ppt", ".txt", ".md", ".rtf", ".csv", ".odt", ".ods", ".epub", ".tex", ".bib"},
    "Archives & Disk Images": {".zip", ".rar", ".7z", ".tar", ".gz", ".bz2", ".xz", ".iso", ".img", ".vhd", ".vhdx", ".vmdk", ".ova", ".wim", ".esd", ".cab"},
    "Installers & Executables": {".exe", ".msi", ".msix", ".appx", ".msp", ".dmg", ".pkg", ".deb", ".rpm"},
    "Code & Config": {".py", ".js", ".ts", ".tsx", ".jsx", ".c", ".cpp", ".h", ".hpp", ".cs", ".java", ".go", ".rs", ".rb", ".php", ".html", ".css", ".scss", ".json", ".yaml", ".yml", ".toml", ".xml", ".sql", ".sh", ".ps1", ".bat", ".ipynb"},
    "Logs, Dumps & Temp": {".log", ".dmp", ".mdmp", ".tmp", ".temp", ".bak", ".old", ".chk", ".etl", ".crdownload", ".part"},
    "Game & Engine Data": {".pak", ".ucas", ".utoc", ".vpk", ".bsa", ".ba2", ".forge", ".rpf", ".wad", ".gcf"},
}

EXT_TO_CAT = {}
for cat, exts in EXT_CATEGORIES.items():
    for e in exts:
        EXT_TO_CAT[e] = cat

PRO_SOURCE_EXTS = {
    ".dwg": "AutoCAD Drawing",
    ".dxf": "CAD Exchange (DXF)",
    ".rvt": "Revit BIM Model",
    ".rfa": "Revit Family",
    ".ifc": "OpenBIM (IFC)",
    ".edb": "ETABS Structural Model",
    ".f2k": "CSI SAFE Model",
    ".s2k": "SAP2000 Model",
    ".e2k": "ETABS Text Model",
    ".db1": "Tekla Structures Model",
    ".rtd": "Autodesk Robot Model",
    ".nwd": "Navisworks Model",
    ".skp": "SketchUp Model",
    ".3dm": "Rhino 3D Model",
    ".blend": "Blender Project",
    ".uproject": "Unreal Engine Project",
    ".psd": "Adobe Photoshop",
    ".ai": "Adobe Illustrator",
    ".prproj": "Adobe Premiere Pro",
    ".aep": "Adobe After Effects",
    ".drp": "DaVinci Resolve Project",
    ".fig": "Figma Design Export",
    ".max": "3ds Max Project",
    ".c4d": "Cinema 4D Project",
}

PRO_CACHE_MARKERS = {"intermediate", "deriveddatacache", "saved", "mediacache", "media cache files", "adobe premiere pro auto-save", "backup"}
PRO_AUTOSAVE_EXTS = {".bak", ".blend1", ".blend2", ".sv$", ".ac$", ".ebk", ".$et", ".$2k"}

SYSTEM_SKIP_DUP_ROOTS = (
    "c:\\windows\\",
    "c:\\program files\\",
    "c:\\program files (x86)\\",
    "c:\\programdata\\",
    "c:\\$recycle.bin\\",
    "c:\\system volume information\\",
    "c:\\recovery\\",
)

NOW_TS = time.time()
DAY_S = 86400


def fmt_gb(b: int) -> float:
    return round(b / (1024**3), 3)


def fmt_mb(b: int) -> float:
    return round(b / (1024**2), 2)


def quick_hash(path: str, size: int) -> str | None:
    try:
        h = hashlib.sha256()
        with open(path, "rb") as f:
            h.update(f.read(65536))
            if size > 131072:
                f.seek(size - 65536)
                h.update(f.read(65536))
        return h.hexdigest()
    except OSError:
        return None


def full_hash(path: str) -> str | None:
    try:
        h = hashlib.sha256()
        with open(path, "rb") as f:
            while True:
                chunk = f.read(1048576)
                if not chunk:
                    break
                h.update(chunk)
        return h.hexdigest()
    except OSError:
        return None


def normalize_stem(name: str) -> str:
    stem = Path(name).stem.lower()
    stem = re.sub(r"[\s_\-]+(copy|final|v\d+|rev\d+|backup|\(\d+\)|\d{4}-\d{2}-\d{2})$", "", stem)
    stem = re.sub(r"\(\d+\)$", "", stem).strip()
    return stem


def get_drives():
    import psutil
    drives = []
    for p in psutil.disk_partitions(all=False):
        if os.path.exists(p.mountpoint) and ("fixed" in p.opts.lower() or "rw" in p.opts.lower()):
            try:
                u = psutil.disk_usage(p.mountpoint)
                drives.append({
                    "drive": p.device.rstrip("\\"),
                    "mountpoint": p.mountpoint,
                    "fstype": p.fstype,
                    "total_bytes": u.total,
                    "used_bytes": u.used,
                    "free_bytes": u.free,
                    "used_percent": u.percent,
                })
            except OSError:
                continue
    return drives


def scan_all():
    t0 = time.time()
    drives = get_drives()

    # Global accumulators
    total_files = 0
    total_dirs = 0
    total_scanned_bytes = 0
    cloud_skipped_files = 0
    reparse_skipped = 0
    hardlink_deduped = 0
    seen_inodes = set()

    inaccessible_dirs = []
    file_type_stats = defaultdict(lambda: {"count": 0, "bytes": 0})
    ext_stats = defaultdict(lambda: {"count": 0, "bytes": 0})

    # Min-heaps for top largest files & dirs
    largest_files_heap = []  # (size, path, ext, mtime, category)
    MAX_LARGEST_FILES = 150

    # Special storage buckets (disjoint tracking by path priority)
    special_buckets = defaultdict(lambda: {"bytes": 0, "count": 0, "examples": []})

    # Duplicate candidates: size -> list of (path, mtime, ctime)
    size_groups_large = defaultdict(list)  # >= 1 MB anywhere non-system
    size_groups_user = defaultdict(list)   # >= 100 KB in user personal folders

    # Forgotten / age buckets (user & data drives, excluding Windows/Program Files)
    age_buckets = {
        "active_under_30d": {"count": 0, "bytes": 0},
        "30d_to_90d": {"count": 0, "bytes": 0},
        "90d_to_180d": {"count": 0, "bytes": 0},
        "180d_to_1y": {"count": 0, "bytes": 0},
        "1y_to_2y": {"count": 0, "bytes": 0},
        "2y_to_5y": {"count": 0, "bytes": 0},
        "over_5y": {"count": 0, "bytes": 0},
    }
    forgotten_candidates = []  # heap of (size, age_days, path, ext, mtime, is_protected)

    # Professional / engineering assets
    pro_assets = defaultdict(lambda: {"tool": "", "count": 0, "bytes": 0, "latest_mtime": 0, "samples": [], "folders": set()})
    pro_caches = []  # (bytes, path, kind)

    # Unnecessary / redundant files
    unnecessary = {
        "temp_files": {"count": 0, "bytes": 0, "samples": []},
        "obsolete_installers": {"count": 0, "bytes": 0, "samples": []},
        "incomplete_downloads": {"count": 0, "bytes": 0, "samples": []},
        "crash_dumps": {"count": 0, "bytes": 0, "samples": []},
        "large_logs": {"count": 0, "bytes": 0, "samples": []},
        "empty_dirs": {"count": 0, "samples": []},
        "broken_shortcuts": {"count": 0, "samples": []},
        "old_archives_downloads": {"count": 0, "bytes": 0, "samples": []},
    }

    # Dev dependency directories (node_modules, venv, target, etc.)
    dev_dirs_found = []  # (bytes, path, kind)

    # Folder size aggregation for interactive hierarchy (up to depth 4)
    folder_sizes = defaultdict(int)
    folder_counts = defaultdict(int)
    folder_children = defaultdict(set)

    # Near-duplicate tracking in user docs/downloads/desktop
    stem_groups = defaultdict(list)

    user_profile_lower = os.path.expanduser("~").lower()
    personal_prefixes = tuple(
        os.path.join(user_profile_lower, sub) + "\\"
        for sub in ("desktop", "documents", "downloads", "pictures", "videos", "music")
    )

    def record_special(bucket: str, sz: int, path: str):
        b = special_buckets[bucket]
        b["bytes"] += sz
        b["count"] += 1
        if len(b["examples"]) < 8 and sz >= 5 * 1024 * 1024:
            b["examples"].append({"path": path, "size_mb": fmt_mb(sz)})

    def classify_special(plower: str, ext: str) -> str | None:
        if "$recycle.bin\\" in plower:
            return "Recycle Bin"
        if "\\appdata\\local\\temp\\" in plower or plower.startswith("c:\\windows\\temp\\"):
            return "Temporary Storage"
        if "\\downloads\\" in plower:
            return "Downloads"
        if "\\node_modules\\" in plower:
            return "node_modules"
        if any(m in plower for m in ("\\.venv\\", "\\venv\\", "\\conda\\envs\\", "\\anaconda3\\envs\\", "\\miniconda3\\envs\\")):
            return "Python / Conda Environments"
        if "\\target\\debug\\" in plower or "\\target\\release\\" in plower:
            return "Rust target/ Build Artifacts"
        if any(m in plower for m in ("\\npm-cache\\", "\\pnpm\\store\\", "\\yarn\\cache\\", "\\pip\\cache\\", "\\uv\\cache\\", "\\.cargo\\registry\\", "\\.nuget\\packages\\", "\\.bun\\install\\cache\\")):
            return "Package Manager Caches"
        if any(m in plower for m in ("\\huggingface\\", "\\.ollama\\", "\\.cache\\torch\\", "\\.cache\\whisper\\", "\\lm-studio\\models\\", "\\comfyui\\models\\")):
            return "AI Models & Caches"
        if any(m in plower for m in ("\\docker\\", "ext4.vhdx")) and ext in (".vhdx", ".vhd", ".raw", ".img"):
            return "Docker & WSL Virtual Disks"
        if any(m in plower for m in ("\\nvidia\\dxCache\\", "\\nvidia\\glcache\\", "\\dxcache\\", "\\shadercache\\", "\\amd\\dxcache\\", "\\intel\\shadercache\\")):
            return "Shader Caches"
        if any(m in plower for m in ("\\steamapps\\", "\\epic games\\", "\\riot games\\", "\\xboxgames\\", "\\ubisoft\\", "\\ea games\\")):
            return "Game Installations"
        if plower.startswith("c:\\windows\\softwaredistribution\\") or plower.startswith("c:\\windows\\installer\\"):
            return "Windows Update & Installer Cache"
        if "\\minidump\\" in plower or "\\crashdumps\\" in plower or ext in (".dmp", ".mdmp"):
            return "Crash Dumps"
        if "\\appdata\\local\\" in plower and ("\\cache\\" in plower or "\\caches\\" in plower or "\\code cache\\" in plower or "\\gpucache\\" in plower):
            return "Application Caches"
        if ext in (".iso", ".wim", ".esd", ".vmdk", ".ova"):
            return "ISO & VM Images"
        return None

    # Iterative DFS per drive to compute exact folder sizes cleanly
    drive_results = []
    for drv in drives:
        root = drv["mountpoint"]
        drv_bytes = 0
        drv_files = 0
        drv_dirs = 0
        drv_inaccessible = 0

        # Track special dev dir roots so we record their total sizes
        tracked_dev_roots = {}  # dir_path -> [kind, bytes]

        # Stack items: (path, depth, parent_dev_root)
        stack = [(root, 0, None)]
        while stack:
            curr, depth, active_dev_root = stack.pop()
            try:
                with os.scandir(curr) as it:
                    entries = list(it)
            except (PermissionError, OSError):
                drv_inaccessible += 1
                if len(inaccessible_dirs) < 250:
                    inaccessible_dirs.append(curr)
                continue

            if not entries and depth >= 1:
                cl = curr.lower()
                if not cl.startswith(SYSTEM_SKIP_DUP_ROOTS):
                    unnecessary["empty_dirs"]["count"] += 1
                    if len(unnecessary["empty_dirs"]["samples"]) < 40:
                        unnecessary["empty_dirs"]["samples"].append(curr)

            dir_direct_bytes = 0
            dir_direct_files = 0
            curr_lower = curr.lower()

            for entry in entries:
                try:
                    st = entry.stat(follow_symlinks=False)
                except OSError:
                    continue

                attrs = getattr(st, "st_file_attributes", 0)
                if attrs & FILE_ATTRIBUTE_REPARSE_POINT:
                    reparse_skipped += 1
                    continue

                if stat.S_ISDIR(st.st_mode):
                    drv_dirs += 1
                    total_dirs += 1
                    ename_l = entry.name.lower()
                    child_dev_root = active_dev_root
                    if active_dev_root is None:
                        if ename_l == "node_modules":
                            child_dev_root = entry.path
                            tracked_dev_roots[entry.path] = ["node_modules", 0]
                        elif ename_l in (".venv", "venv", "__pycache__"):
                            child_dev_root = entry.path
                            tracked_dev_roots[entry.path] = ["Python env/cache", 0]
                        elif ename_l == "target" and os.path.exists(os.path.join(curr, "Cargo.toml")):
                            child_dev_root = entry.path
                            tracked_dev_roots[entry.path] = ["Rust target", 0]
                        elif ename_l in PRO_CACHE_MARKERS and not curr_lower.startswith(SYSTEM_SKIP_DUP_ROOTS):
                            child_dev_root = entry.path
                            tracked_dev_roots[entry.path] = ["Project Cache/Autosave", 0]

                    if depth < 4:
                        folder_children[curr].add(entry.path)
                    stack.append((entry.path, depth + 1, child_dev_root))

                elif stat.S_ISREG(st.st_mode):
                    if attrs & CLOUD_FLAGS:
                        cloud_skipped_files += 1
                        continue

                    # Hardlink deduplication
                    if st.st_nlink > 1 and st.st_ino != 0:
                        inode_key = (st.st_dev, st.st_ino)
                        if inode_key in seen_inodes:
                            hardlink_deduped += 1
                            continue
                        seen_inodes.add(inode_key)

                    sz = st.st_size
                    drv_bytes += sz
                    drv_files += 1
                    total_files += 1
                    total_scanned_bytes += sz
                    dir_direct_bytes += sz
                    dir_direct_files += 1

                    if active_dev_root is not None:
                        tracked_dev_roots[active_dev_root][1] += sz

                    epath = entry.path
                    elower = epath.lower()
                    ext = os.path.splitext(entry.name)[1].lower()
                    cat = EXT_TO_CAT.get(ext, "Other")

                    file_type_stats[cat]["count"] += 1
                    file_type_stats[cat]["bytes"] += sz
                    if ext:
                        ext_stats[ext]["count"] += 1
                        ext_stats[ext]["bytes"] += sz

                    # Largest files heap
                    if sz >= 20 * 1024 * 1024:
                        item = (sz, epath, ext, int(st.st_mtime), cat)
                        if len(largest_files_heap) < MAX_LARGEST_FILES:
                            heapq.heappush(largest_files_heap, item)
                        elif sz > largest_files_heap[0][0]:
                            heapq.heapreplace(largest_files_heap, item)

                    # Special buckets
                    sb = classify_special(elower, ext)
                    if sb:
                        record_special(sb, sz, epath)

                    is_sys = elower.startswith(SYSTEM_SKIP_DUP_ROOTS)

                    # Professional / engineering assets
                    if ext in PRO_SOURCE_EXTS and not is_sys:
                        pa = pro_assets[ext]
                        pa["tool"] = PRO_SOURCE_EXTS[ext]
                        pa["count"] += 1
                        pa["bytes"] += sz
                        if st.st_mtime > pa["latest_mtime"]:
                            pa["latest_mtime"] = int(st.st_mtime)
                        pa["folders"].add(os.path.dirname(epath))
                        if len(pa["samples"]) < 10:
                            pa["samples"].append({"path": epath, "size_mb": fmt_mb(sz), "mtime": int(st.st_mtime)})

                    # Duplicates eligibility (skip system dirs & node_modules & .git)
                    if not is_sys and "\\node_modules\\" not in elower and "\\.git\\" not in elower:
                        if sz >= 1024 * 1024:
                            size_groups_large[sz].append((epath, int(st.st_mtime), int(st.st_ctime)))
                        elif sz >= 100 * 1024 and elower.startswith(personal_prefixes):
                            size_groups_user[sz].append((epath, int(st.st_mtime), int(st.st_ctime)))

                        # Near-duplicate grouping for personal docs/downloads/desktop
                        if sz >= 50 * 1024 and elower.startswith(personal_prefixes) and ext in (
                            ".pdf", ".docx", ".xlsx", ".pptx", ".dwg", ".rvt", ".blend", ".psd", ".zip", ".rar", ".mp4", ".png", ".jpg"
                        ):
                            norm = normalize_stem(entry.name)
                            if len(norm) >= 4:
                                stem_groups[(norm, ext)].append((epath, sz, int(st.st_mtime)))

                        # Age buckets (non-system files)
                        age_days = max(0, (NOW_TS - st.st_mtime) / DAY_S)
                        if age_days < 30:
                            bk = "active_under_30d"
                        elif age_days < 90:
                            bk = "30d_to_90d"
                        elif age_days < 180:
                            bk = "90d_to_180d"
                        elif age_days < 365:
                            bk = "180d_to_1y"
                        elif age_days < 730:
                            bk = "1y_to_2y"
                        elif age_days < 1825:
                            bk = "2y_to_5y"
                        else:
                            bk = "over_5y"
                        age_buckets[bk]["count"] += 1
                        age_buckets[bk]["bytes"] += sz

                        # Forgotten large candidates (>180 days & >= 10 MB)
                        if age_days >= 180 and sz >= 10 * 1024 * 1024:
                            is_prot = ext in PRO_SOURCE_EXTS
                            f_item = (sz, int(age_days), epath, ext, int(st.st_mtime), is_prot)
                            if len(forgotten_candidates) < 120:
                                heapq.heappush(forgotten_candidates, f_item)
                            elif sz > forgotten_candidates[0][0]:
                                heapq.heapreplace(forgotten_candidates, f_item)

                        # Unnecessary / redundant checks
                        if ext in (".crdownload", ".part", ".opdownload"):
                            unnecessary["incomplete_downloads"]["count"] += 1
                            unnecessary["incomplete_downloads"]["bytes"] += sz
                            if len(unnecessary["incomplete_downloads"]["samples"]) < 25:
                                unnecessary["incomplete_downloads"]["samples"].append({"path": epath, "size_mb": fmt_mb(sz)})
                        elif ext in (".dmp", ".mdmp"):
                            unnecessary["crash_dumps"]["count"] += 1
                            unnecessary["crash_dumps"]["bytes"] += sz
                            if len(unnecessary["crash_dumps"]["samples"]) < 25:
                                unnecessary["crash_dumps"]["samples"].append({"path": epath, "size_mb": fmt_mb(sz)})
                        elif ext == ".log" and sz >= 5 * 1024 * 1024:
                            unnecessary["large_logs"]["count"] += 1
                            unnecessary["large_logs"]["bytes"] += sz
                            if len(unnecessary["large_logs"]["samples"]) < 25:
                                unnecessary["large_logs"]["samples"].append({"path": epath, "size_mb": fmt_mb(sz)})
                        elif "\\downloads\\" in elower and ext in (".exe", ".msi", ".msix") and age_days >= 30:
                            unnecessary["obsolete_installers"]["count"] += 1
                            unnecessary["obsolete_installers"]["bytes"] += sz
                            if len(unnecessary["obsolete_installers"]["samples"]) < 30:
                                unnecessary["obsolete_installers"]["samples"].append({"path": epath, "size_mb": fmt_mb(sz), "age_days": int(age_days)})
                        elif "\\downloads\\" in elower and ext in (".zip", ".rar", ".7z", ".iso") and age_days >= 90 and sz >= 50 * 1024 * 1024:
                            unnecessary["old_archives_downloads"]["count"] += 1
                            unnecessary["old_archives_downloads"]["bytes"] += sz
                            if len(unnecessary["old_archives_downloads"]["samples"]) < 25:
                                unnecessary["old_archives_downloads"]["samples"].append({"path": epath, "size_mb": fmt_mb(sz), "age_days": int(age_days)})
                        elif "\\appdata\\local\\temp\\" in elower:
                            unnecessary["temp_files"]["count"] += 1
                            unnecessary["temp_files"]["bytes"] += sz
                            if len(unnecessary["temp_files"]["samples"]) < 20 and sz >= 1024 * 1024:
                                unnecessary["temp_files"]["samples"].append({"path": epath, "size_mb": fmt_mb(sz)})

            # Roll up folder size to ancestor paths up to depth 4
            if dir_direct_bytes > 0 or dir_direct_files > 0:
                p = curr
                d = depth
                while True:
                    if d <= 4:
                        folder_sizes[p] += dir_direct_bytes
                        folder_counts[p] += dir_direct_files
                    parent = os.path.dirname(p)
                    if parent == p:
                        break
                    p = parent
                    d -= 1

        # Record dev dirs from this drive
        for dpath, (dkind, dsz) in tracked_dev_roots.items():
            if dsz >= 5 * 1024 * 1024:
                if dkind == "Project Cache/Autosave":
                    pro_caches.append({"path": dpath, "kind": dkind, "bytes": dsz, "size_mb": fmt_mb(dsz)})
                else:
                    dev_dirs_found.append({"path": dpath, "kind": dkind, "bytes": dsz, "size_mb": fmt_mb(dsz)})

        drive_results.append({
            **drv,
            "total_gb": fmt_gb(drv["total_bytes"]),
            "used_gb": fmt_gb(drv["used_bytes"]),
            "free_gb": fmt_gb(drv["free_bytes"]),
            "scanned_bytes": drv_bytes,
            "scanned_gb": fmt_gb(drv_bytes),
            "files_count": drv_files,
            "dirs_count": drv_dirs,
            "inaccessible_dirs_count": drv_inaccessible,
        })
        print(f"[*] Scanned {root}: {drv_files:,} files, {fmt_gb(drv_bytes)} GB ({drv_inaccessible} inaccessible dirs)")

    # Build hierarchical folder tree for interactive Treemap / Sunburst / Folder Explorer
    def build_tree(path: str, depth: int = 0) -> dict:
        sz = folder_sizes.get(path, 0)
        node = {
            "name": os.path.basename(path) or path,
            "path": path,
            "bytes": sz,
            "gb": fmt_gb(sz),
            "files": folder_counts.get(path, 0),
        }
        if depth < 3:
            kids = sorted(folder_children.get(path, []), key=lambda c: folder_sizes.get(c, 0), reverse=True)
            top_kids = [build_tree(k, depth + 1) for k in kids[:15] if folder_sizes.get(k, 0) >= 50 * 1024 * 1024]
            if top_kids:
                node["children"] = top_kids
        return node

    hierarchy = [build_tree(d["mountpoint"], 0) for d in drives]

    # Top 80 largest directories (depth 1..3)
    top_dirs = []
    for p, sz in folder_sizes.items():
        if sz >= 200 * 1024 * 1024 and len(p) > 3:
            top_dirs.append({"path": p, "bytes": sz, "gb": fmt_gb(sz), "files": folder_counts[p]})
    top_dirs.sort(key=lambda x: x["bytes"], reverse=True)
    top_dirs = top_dirs[:80]

    # === DUPLICATE FILE VERIFICATION (2-stage SHA-256) ===
    print("[*] Verifying exact duplicates via two-stage SHA-256...")
    candidate_groups = []
    for sz, flist in size_groups_large.items():
        if len(flist) >= 2:
            candidate_groups.append((sz, flist))
    for sz, flist in size_groups_user.items():
        if len(flist) >= 2:
            candidate_groups.append((sz, flist))

    # Sort by potential savings descending, cap hashing workload to top 600 size groups so we don't thrash SSD
    candidate_groups.sort(key=lambda x: x[0] * (len(x[1]) - 1), reverse=True)
    verified_dup_groups = []
    total_dup_recoverable = 0
    total_dup_files = 0

    for sz, flist in candidate_groups[:600]:
        qmap = defaultdict(list)
        for item in flist[:30]:
            qh = quick_hash(item[0], sz)
            if qh:
                qmap[qh].append(item)
        for qh, qitems in qmap.items():
            if len(qitems) < 2:
                continue
            fmap = defaultdict(list)
            for item in qitems:
                fh = full_hash(item[0])
                if fh:
                    fmap[fh].append(item)
            for fh, fitems in fmap.items():
                if len(fitems) < 2:
                    continue
                # Pick recommended copy to retain:
                # Prefer non-Downloads, non-Temp, shorter/cleaner path, then newest mtime
                def retain_score(it):
                    pl = it[0].lower()
                    pen = 0
                    if "\\downloads\\" in pl:
                        pen += 50
                    if "\\temp\\" in pl or "\\backup" in pl or "copy" in pl:
                        pen += 40
                    return (pen, len(pl), -it[1])

                sorted_items = sorted(fitems, key=retain_score)
                keep = sorted_items[0]
                ext = os.path.splitext(keep[0])[1].lower()
                rec_bytes = sz * (len(sorted_items) - 1)
                total_dup_recoverable += rec_bytes
                total_dup_files += len(sorted_items) - 1

                reason = "Located in primary non-Download/non-Temp directory with cleanest path"
                if "\\downloads\\" in keep[0].lower():
                    reason = "Newest/cleanest copy among Downloads duplicates"

                verified_dup_groups.append({
                    "hash_sha256": fh[:16],
                    "file_size_bytes": sz,
                    "file_size_mb": fmt_mb(sz),
                    "copies": len(sorted_items),
                    "recoverable_bytes": rec_bytes,
                    "recoverable_mb": fmt_mb(rec_bytes),
                    "category": EXT_TO_CAT.get(ext, "Other"),
                    "verification_method": "Exact SHA-256 content hash",
                    "recommended_keep": keep[0],
                    "reason": reason,
                    "files": [
                        {
                            "name": os.path.basename(it[0]),
                            "path": it[0],
                            "mtime": datetime.fromtimestamp(it[1], tz=timezone.utc).isoformat(),
                            "ctime": datetime.fromtimestamp(it[2], tz=timezone.utc).isoformat(),
                            "is_recommended_keep": it[0] == keep[0],
                        }
                        for it in sorted_items
                    ],
                })

    verified_dup_groups.sort(key=lambda x: x["recoverable_bytes"], reverse=True)

    # Near-duplicates (different sizes or similar normalized names in personal folders)
    near_dups = []
    for (norm, ext), items in stem_groups.items():
        if len(items) >= 2:
            sizes = {it[1] for it in items}
            if len(sizes) > 1:  # distinct content sizes -> versioned / near-duplicate
                near_dups.append({
                    "normalized_name": norm + ext,
                    "count": len(items),
                    "total_mb": fmt_mb(sum(it[1] for it in items)),
                    "note": "Possible versioned/near-duplicate (different sizes — requires manual review)",
                    "files": [
                        {"path": it[0], "size_mb": fmt_mb(it[1]), "mtime": datetime.fromtimestamp(it[2], tz=timezone.utc).isoformat()}
                        for it in sorted(items, key=lambda x: x[2], reverse=True)[:8]
                    ],
                })
    near_dups.sort(key=lambda x: x["total_mb"], reverse=True)

    # Serialize outputs
    now_iso = datetime.now(timezone.utc).isoformat()
    elapsed = round(time.time() - t0, 1)

    storage_out = {
        "generated_at": now_iso,
        "scan_duration_seconds": elapsed,
        "summary": {
            "drives_scanned": len(drive_results),
            "total_capacity_gb": fmt_gb(sum(d["total_bytes"] for d in drive_results)),
            "total_used_gb": fmt_gb(sum(d["used_bytes"] for d in drive_results)),
            "total_free_gb": fmt_gb(sum(d["free_bytes"] for d in drive_results)),
            "total_scanned_gb": fmt_gb(total_scanned_bytes),
            "total_files_inspected": total_files,
            "total_dirs_inspected": total_dirs,
            "cloud_only_files_skipped": cloud_skipped_files,
            "reparse_points_skipped": reparse_skipped,
            "hardlinks_deduplicated": hardlink_deduped,
            "inaccessible_dirs_count": sum(d["inaccessible_dirs_count"] for d in drive_results),
        },
        "drives": drive_results,
        "by_category": sorted(
            [{"category": k, "count": v["count"], "bytes": v["bytes"], "gb": fmt_gb(v["bytes"])} for k, v in file_type_stats.items()],
            key=lambda x: x["bytes"],
            reverse=True,
        ),
        "top_extensions": sorted(
            [{"ext": k, "count": v["count"], "bytes": v["bytes"], "gb": fmt_gb(v["bytes"])} for k, v in ext_stats.items()],
            key=lambda x: x["bytes"],
            reverse=True,
        )[:30],
        "special_buckets": sorted(
            [{"bucket": k, "count": v["count"], "bytes": v["bytes"], "gb": fmt_gb(v["bytes"]), "examples": v["examples"]} for k, v in special_buckets.items()],
            key=lambda x: x["bytes"],
            reverse=True,
        ),
        "largest_files": [
            {
                "path": p,
                "name": os.path.basename(p),
                "bytes": sz,
                "gb": fmt_gb(sz),
                "mb": fmt_mb(sz),
                "ext": ext,
                "category": cat,
                "mtime": datetime.fromtimestamp(mt, tz=timezone.utc).isoformat(),
            }
            for sz, p, ext, mt, cat in sorted(largest_files_heap, reverse=True)
        ],
        "largest_dirs": top_dirs,
        "hierarchy": hierarchy,
        "inaccessible_dirs_sample": inaccessible_dirs[:100],
    }
    (DATA_DIR / "storage.json").write_text(json.dumps(storage_out, indent=2), encoding="utf-8")

    dups_out = {
        "generated_at": now_iso,
        "summary": {
            "verified_groups_count": len(verified_dup_groups),
            "verified_redundant_files": total_dup_files,
            "total_recoverable_bytes": total_dup_recoverable,
            "total_recoverable_gb": fmt_gb(total_dup_recoverable),
            "near_duplicate_groups_count": len(near_dups),
        },
        "verified_groups": verified_dup_groups[:150],
        "near_duplicates": near_dups[:60],
    }
    (DATA_DIR / "duplicates.json").write_text(json.dumps(dups_out, indent=2), encoding="utf-8")

    forgotten_out = {
        "generated_at": now_iso,
        "age_buckets": {k: {**v, "gb": fmt_gb(v["bytes"])} for k, v in age_buckets.items()},
        "large_forgotten_files": [
            {
                "path": p,
                "name": os.path.basename(p),
                "bytes": sz,
                "mb": fmt_mb(sz),
                "age_days": ad,
                "ext": ext,
                "mtime": datetime.fromtimestamp(mt, tz=timezone.utc).isoformat(),
                "classification": "Protected (Engineering/Creative Asset)" if is_prot else ("Archive Recommended" if ad >= 365 else "Review Required"),
            }
            for sz, ad, p, ext, mt, is_prot in sorted(forgotten_candidates, reverse=True)
        ],
    }
    (DATA_DIR / "forgotten_files.json").write_text(json.dumps(forgotten_out, indent=2), encoding="utf-8")

    projects_out = {
        "generated_at": now_iso,
        "summary": {
            "total_asset_types": len(pro_assets),
            "total_protected_files": sum(v["count"] for v in pro_assets.values()),
            "total_protected_gb": fmt_gb(sum(v["bytes"] for v in pro_assets.values())),
            "project_cache_dirs_count": len(pro_caches),
            "project_cache_gb": fmt_gb(sum(c["bytes"] for c in pro_caches)),
        },
        "assets_by_type": sorted(
            [
                {
                    "ext": k,
                    "tool": v["tool"],
                    "count": v["count"],
                    "bytes": v["bytes"],
                    "gb": fmt_gb(v["bytes"]),
                    "folder_count": len(v["folders"]),
                    "top_folders": sorted(list(v["folders"]))[:10],
                    "latest_mtime": datetime.fromtimestamp(v["latest_mtime"], tz=timezone.utc).isoformat() if v["latest_mtime"] else None,
                    "samples": v["samples"],
                }
                for k, v in pro_assets.items()
            ],
            key=lambda x: x["bytes"],
            reverse=True,
        ),
        "project_caches": sorted(pro_caches, key=lambda x: x["bytes"], reverse=True)[:50],
    }
    (DATA_DIR / "projects.json").write_text(json.dumps(projects_out, indent=2), encoding="utf-8")

    unnecessary_out = {
        "generated_at": now_iso,
        "categories": {
            k: {**v, "gb": fmt_gb(v.get("bytes", 0))} for k, v in unnecessary.items()
        },
        "dev_dirs": sorted(dev_dirs_found, key=lambda x: x["bytes"], reverse=True)[:100],
    }
    (DATA_DIR / "unnecessary_files.json").write_text(json.dumps(unnecessary_out, indent=2), encoding="utf-8")

    print(
        f"[OK] Storage scan complete in {elapsed}s: {total_files:,} files, "
        f"{len(verified_dup_groups)} verified dup groups ({fmt_gb(total_dup_recoverable)} GB recoverable), "
        f"{len(pro_assets)} engineering/creative asset types."
    )


if __name__ == "__main__":
    scan_all()

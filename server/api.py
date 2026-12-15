"""ATLAS — Localhost-Only Interactive API & Static Dashboard Server (127.0.0.1:8742)"""
import json
import mimetypes
import os
import subprocess
import sys
import tempfile
import threading
import time
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlparse
import psutil

BASE_DIR = Path(__file__).resolve().parent.parent
DATA_DIR = BASE_DIR / "data"
DIST_DIR = BASE_DIR / "dashboard" / "dist"
ENGINE_DIR = BASE_DIR / "engine"
RUST_ACTION_BIN = BASE_DIR / "rust-scanner" / "target" / "release" / "atlas_action.exe"

HOST = "127.0.0.1"
PORT = int(os.environ.get("ATLAS_PORT", "8742"))

DATASETS = [
    "summary", "system_inventory", "hardware_health", "performance",
    "storage", "duplicates", "forgotten_files", "projects",
    "unnecessary_files", "git_repos", "worktrees", "ai_workspaces",
    "dev_dependencies", "applications", "os_health", "security",
    "classification", "cleanup_plan", "tools_registry", "audit_history",
]

PROTECTED_ROOTS = (
    "c:\\windows",
    "c:\\program files",
    "c:\\program files (x86)",
    "c:\\programdata",
    "c:\\recovery",
    "c:\\system volume information",
)

scan_state = {
    "running": False,
    "category": None,
    "started_at": None,
    "finished_at": None,
    "last_exit_code": None,
    "log_tail": [],
}
scan_lock = threading.Lock()
_sync_lock = threading.Lock()
_prev_io = {"t": time.time(), "disk": psutil.disk_io_counters(), "net": psutil.net_io_counters()}


def _norm_win_path(path: str) -> str:
    """Normalize a Windows path for case-insensitive, separator-agnostic matching."""
    p = str(path or "").strip().replace("/", "\\")
    if not p:
        return ""
    if p.startswith("\\\\?\\") or p.startswith("\\\\.\\"):
        p = p[4:]
    prefix = "\\\\" if p.startswith("\\\\") else ""
    rest = p[2:] if prefix else p
    while "\\\\" in rest:
        rest = rest.replace("\\\\", "\\")
    p = prefix + rest
    if len(p) > 3 and p.endswith("\\"):
        p = p.rstrip("\\")
    return p.lower()


def _is_recycled(path: str, recycled_set: set[str]) -> bool:
    np = _norm_win_path(path)
    if not np:
        return False
    if np in recycled_set:
        return True
    return any(np.startswith(r + "\\") for r in recycled_set)


def _safe_read_json(path: Path) -> dict | None:
    if not path.exists():
        return None
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else None
    except Exception:
        return None


def _atomic_write_json(path: Path, data: dict) -> None:
    """Atomically write JSON via same-directory temp file + fsync + os.replace."""
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=str(path.parent))
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            json.dump(data, f, indent=2)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp_path, path)
    except Exception:
        tmp_path.unlink(missing_ok=True)
        raise


def sync_after_recycle(recycled_paths: list[str], data_dir: Path | None = None) -> dict:
    """Incrementally update storage.json, duplicates.json, forgotten_files.json, and summary.json
    after files/directories are moved to the Recycle Bin so KPIs update live without a full rescan.
    Handles missing or partial JSON files gracefully and writes atomically.
    """
    base = Path(data_dir) if data_dir is not None else DATA_DIR
    recycled_set = {np for p in (recycled_paths or []) if (np := _norm_win_path(p))}
    if not recycled_set:
        return {
            "updated_files": [],
            "removed_paths_count": 0,
            "pruned_duplicate_groups": 0,
            "freed_bytes_synced": 0,
        }

    updated_files: list[str] = []
    unique_removed_bytes: dict[str, int] = {}
    pruned_groups = 0
    dups_changed = False
    new_dup_summary: dict | None = None
    prev_dup_recoverable_bytes = 0
    new_dup_recoverable_bytes = 0

    with _sync_lock:
        # 1. Update storage.json
        storage_path = base / "storage.json"
        storage = _safe_read_json(storage_path)
        if storage is not None:
            storage_changed = False
            removed_largest_count = 0
            removed_largest_bytes = 0

            largest = storage.get("largest_files")
            if isinstance(largest, list):
                kept_largest = []
                for entry in largest:
                    if not isinstance(entry, dict):
                        kept_largest.append(entry)
                        continue
                    ep = entry.get("path", "")
                    if _is_recycled(ep, recycled_set):
                        sz = int(entry.get("bytes") or round(float(entry.get("mb", 0) or 0) * (1024**2)))
                        np = _norm_win_path(ep)
                        unique_removed_bytes[np] = max(unique_removed_bytes.get(np, 0), sz)
                        removed_largest_count += 1
                        removed_largest_bytes += sz
                        storage_changed = True
                    else:
                        kept_largest.append(entry)
                if storage_changed:
                    storage["largest_files"] = kept_largest

            buckets = storage.get("special_buckets")
            if isinstance(buckets, list):
                for bucket in buckets:
                    if not isinstance(bucket, dict):
                        continue
                    examples = bucket.get("examples")
                    if not isinstance(examples, list):
                        continue
                    kept_ex = []
                    b_rem_cnt = 0
                    b_rem_bytes = 0
                    for ex in examples:
                        if isinstance(ex, dict) and _is_recycled(ex.get("path", ""), recycled_set):
                            ex_bytes = int(ex.get("bytes") or round(float(ex.get("size_mb", 0) or 0) * (1024**2)))
                            np = _norm_win_path(ex.get("path", ""))
                            unique_removed_bytes[np] = max(unique_removed_bytes.get(np, 0), ex_bytes)
                            b_rem_cnt += 1
                            b_rem_bytes += ex_bytes
                        else:
                            kept_ex.append(ex)
                    if b_rem_cnt > 0:
                        bucket["examples"] = kept_ex
                        if isinstance(bucket.get("count"), (int, float)):
                            bucket["count"] = max(0, int(bucket["count"]) - b_rem_cnt)
                        if isinstance(bucket.get("bytes"), (int, float)):
                            new_b = max(0, int(bucket["bytes"]) - b_rem_bytes)
                            bucket["bytes"] = new_b
                            bucket["gb"] = round(new_b / (1024**3), 3)
                        storage_changed = True

            s_sum = storage.get("summary")
            if storage_changed and isinstance(s_sum, dict) and (removed_largest_count > 0 or removed_largest_bytes > 0):
                removed_gb = removed_largest_bytes / (1024**3)
                if isinstance(s_sum.get("total_files_inspected"), (int, float)):
                    s_sum["total_files_inspected"] = max(0, int(s_sum["total_files_inspected"]) - removed_largest_count)
                if isinstance(s_sum.get("total_scanned_gb"), (int, float)):
                    s_sum["total_scanned_gb"] = round(max(0.0, float(s_sum["total_scanned_gb"]) - removed_gb), 3)
                if isinstance(s_sum.get("total_used_gb"), (int, float)):
                    s_sum["total_used_gb"] = round(max(0.0, float(s_sum["total_used_gb"]) - removed_gb), 3)
                if isinstance(s_sum.get("total_free_gb"), (int, float)):
                    s_sum["total_free_gb"] = round(float(s_sum["total_free_gb"]) + removed_gb, 3)

            if storage_changed:
                _atomic_write_json(storage_path, storage)
                updated_files.append("storage.json")

        # 2. Update duplicates.json
        dups_path = base / "duplicates.json"
        dups = _safe_read_json(dups_path)
        if dups is not None:
            existing_sum = dups.get("summary") if isinstance(dups.get("summary"), dict) else {}
            groups = dups.get("verified_groups")
            if isinstance(groups, list):
                if isinstance(existing_sum.get("total_recoverable_bytes"), (int, float)):
                    prev_dup_recoverable_bytes = int(existing_sum["total_recoverable_bytes"])
                else:
                    prev_dup_recoverable_bytes = sum(
                        int(g.get("recoverable_bytes", 0) or 0) for g in groups if isinstance(g, dict)
                    )

                new_groups = []
                for g in groups:
                    if not isinstance(g, dict):
                        new_groups.append(g)
                        continue
                    files = g.get("files")
                    if not isinstance(files, list):
                        new_groups.append(g)
                        continue

                    fsize_bytes = int(
                        g.get("file_size_bytes")
                        or round(float(g.get("file_size_mb", 0) or 0) * (1024**2))
                    )
                    kept_files = []
                    removed_in_group = 0
                    for f in files:
                        if isinstance(f, dict) and _is_recycled(f.get("path", ""), recycled_set):
                            np = _norm_win_path(f.get("path", ""))
                            unique_removed_bytes[np] = max(unique_removed_bytes.get(np, 0), fsize_bytes)
                            removed_in_group += 1
                        else:
                            kept_files.append(f)

                    if removed_in_group > 0:
                        dups_changed = True
                        if len(kept_files) < 2:
                            pruned_groups += 1
                            continue
                        rec_bytes = fsize_bytes * (len(kept_files) - 1)
                        g["files"] = kept_files
                        g["copies"] = len(kept_files)
                        g["recoverable_bytes"] = rec_bytes
                        g["recoverable_mb"] = round(rec_bytes / (1024**2), 2)
                        if not any(isinstance(f, dict) and f.get("is_recommended_keep") for f in kept_files):
                            if isinstance(kept_files[0], dict):
                                kept_files[0]["is_recommended_keep"] = True
                                g["recommended_keep"] = kept_files[0].get("path", "")
                        new_groups.append(g)
                    else:
                        new_groups.append(g)

                if dups_changed:
                    dups["verified_groups"] = new_groups

            near = dups.get("near_duplicates")
            if isinstance(near, list):
                new_near = []
                near_changed = False
                for ng in near:
                    if not isinstance(ng, dict) or not isinstance(ng.get("files"), list):
                        new_near.append(ng)
                        continue
                    kept_nf = [
                        f for f in ng["files"]
                        if not (isinstance(f, dict) and _is_recycled(f.get("path", ""), recycled_set))
                    ]
                    if len(kept_nf) != len(ng["files"]):
                        near_changed = True
                        if len(kept_nf) < 2:
                            continue
                        ng["files"] = kept_nf
                        ng["count"] = len(kept_nf)
                        ng["total_mb"] = round(
                            sum(float(f.get("size_mb", 0) or 0) for f in kept_nf if isinstance(f, dict)), 2
                        )
                    new_near.append(ng)
                if near_changed:
                    dups["near_duplicates"] = new_near
                    dups_changed = True

            if dups_changed:
                vgroups = dups.get("verified_groups") if isinstance(dups.get("verified_groups"), list) else []
                new_dup_recoverable_bytes = sum(
                    int(g.get("recoverable_bytes", 0) or 0) for g in vgroups if isinstance(g, dict)
                )
                redundant_files = sum(
                    max(0, len(g.get("files", [])) - 1) for g in vgroups if isinstance(g, dict) and isinstance(g.get("files"), list)
                )
                d_sum = dups.get("summary")
                if not isinstance(d_sum, dict):
                    d_sum = {}
                    dups["summary"] = d_sum
                d_sum["verified_groups_count"] = len(vgroups)
                d_sum["verified_redundant_files"] = redundant_files
                d_sum["total_recoverable_bytes"] = new_dup_recoverable_bytes
                d_sum["total_recoverable_gb"] = round(new_dup_recoverable_bytes / (1024**3), 3)
                if isinstance(dups.get("near_duplicates"), list):
                    d_sum["near_duplicate_groups_count"] = len(dups["near_duplicates"])
                new_dup_summary = dict(d_sum)

                _atomic_write_json(dups_path, dups)
                updated_files.append("duplicates.json")

        # 3. Update forgotten_files.json if present
        forgotten_path = base / "forgotten_files.json"
        forgotten = _safe_read_json(forgotten_path)
        if forgotten is not None and isinstance(forgotten.get("large_forgotten_files"), list):
            kept_f = []
            f_changed = False
            for entry in forgotten["large_forgotten_files"]:
                if isinstance(entry, dict) and _is_recycled(entry.get("path", ""), recycled_set):
                    sz = int(entry.get("bytes") or round(float(entry.get("mb", 0) or 0) * (1024**2)))
                    np = _norm_win_path(entry.get("path", ""))
                    unique_removed_bytes[np] = max(unique_removed_bytes.get(np, 0), sz)
                    f_changed = True
                else:
                    kept_f.append(entry)
            if f_changed:
                forgotten["large_forgotten_files"] = kept_f
                _atomic_write_json(forgotten_path, forgotten)
                updated_files.append("forgotten_files.json")

        # 4. Update cached KPIs in summary.json if present
        summary_path = base / "summary.json"
        summary = _safe_read_json(summary_path)
        if summary is not None and isinstance(summary.get("kpis"), dict):
            kpis = summary["kpis"]
            summary_changed = False
            total_unique_removed_files = len(unique_removed_bytes)
            total_unique_removed_bytes = sum(unique_removed_bytes.values())
            total_unique_removed_gb = total_unique_removed_bytes / (1024**3)

            if dups_changed and new_dup_summary is not None:
                if "verified_duplicate_files" in kpis:
                    kpis["verified_duplicate_files"] = new_dup_summary["verified_redundant_files"]
                    summary_changed = True
                if "verified_duplicate_groups" in kpis:
                    kpis["verified_duplicate_groups"] = new_dup_summary["verified_groups_count"]
                    summary_changed = True

            dup_rec_delta_gb = (
                max(0, prev_dup_recoverable_bytes - new_dup_recoverable_bytes) / (1024**3)
                if dups_changed
                else 0.0
            )
            recoverable_delta_gb = max(dup_rec_delta_gb, total_unique_removed_gb)

            if total_unique_removed_files > 0:
                if isinstance(kpis.get("files_inspected"), (int, float)):
                    kpis["files_inspected"] = max(0, int(kpis["files_inspected"]) - total_unique_removed_files)
                    summary_changed = True
                if isinstance(kpis.get("total_used_gb"), (int, float)):
                    kpis["total_used_gb"] = round(max(0.0, float(kpis["total_used_gb"]) - total_unique_removed_gb), 3)
                    summary_changed = True
                if isinstance(kpis.get("total_free_gb"), (int, float)):
                    kpis["total_free_gb"] = round(float(kpis["total_free_gb"]) + total_unique_removed_gb, 3)
                    summary_changed = True

            if recoverable_delta_gb > 0:
                if isinstance(kpis.get("estimated_recoverable_gb"), (int, float)):
                    kpis["estimated_recoverable_gb"] = round(
                        max(0.0, float(kpis["estimated_recoverable_gb"]) - recoverable_delta_gb), 2
                    )
                    summary_changed = True
                if isinstance(kpis.get("low_risk_recoverable_gb"), (int, float)):
                    kpis["low_risk_recoverable_gb"] = round(
                        max(0.0, float(kpis["low_risk_recoverable_gb"]) - recoverable_delta_gb), 2
                    )
                    summary_changed = True

            if summary_changed:
                _atomic_write_json(summary_path, summary)
                updated_files.append("summary.json")

    return {
        "updated_files": updated_files,
        "removed_paths_count": len(unique_removed_bytes),
        "pruned_duplicate_groups": pruned_groups,
        "freed_bytes_synced": sum(unique_removed_bytes.values()),
    }


def get_live_telemetry():
    now = time.time()
    dt = max(now - _prev_io["t"], 0.2)
    disk_now = psutil.disk_io_counters()
    net_now = psutil.net_io_counters()
    read_mb_s = round((disk_now.read_bytes - _prev_io["disk"].read_bytes) / (1024**2) / dt, 2) if disk_now and _prev_io["disk"] else 0
    write_mb_s = round((disk_now.write_bytes - _prev_io["disk"].write_bytes) / (1024**2) / dt, 2) if disk_now and _prev_io["disk"] else 0
    recv_mb_s = round((net_now.bytes_recv - _prev_io["net"].bytes_recv) / (1024**2) / dt, 3) if net_now and _prev_io["net"] else 0
    sent_mb_s = round((net_now.bytes_sent - _prev_io["net"].bytes_sent) / (1024**2) / dt, 3) if net_now and _prev_io["net"] else 0
    _prev_io["t"] = now
    _prev_io["disk"] = disk_now
    _prev_io["net"] = net_now

    vm = psutil.virtual_memory()
    sm = psutil.swap_memory()
    cpu_pct = psutil.cpu_percent(interval=0.1)

    gpu = None
    try:
        out = subprocess.check_output(
            ["nvidia-smi", "--query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw", "--format=csv,noheader,nounits"],
            stderr=subprocess.DEVNULL, text=True, timeout=3,
        ).strip()
        if out:
            p = [x.strip() for x in out.splitlines()[0].split(",")]
            if len(p) >= 5:
                gpu = {
                    "util_pct": float(p[0]) if p[0].replace(".", "").isdigit() else 0,
                    "vram_used_mb": int(float(p[1])) if p[1].replace(".", "").isdigit() else 0,
                    "vram_total_mb": int(float(p[2])) if p[2].replace(".", "").isdigit() else 0,
                    "temp_c": float(p[3]) if p[3].replace(".", "").isdigit() else 0,
                    "power_w": float(p[4]) if p[4].replace(".", "").isdigit() else 0,
                }
    except Exception:
        pass

    return {
        "timestamp": datetime.now(timezone.utc).isoformat(),
        "cpu_percent": cpu_pct,
        "ram_percent": vm.percent,
        "ram_used_gb": round(vm.used / (1024**3), 2),
        "ram_total_gb": round(vm.total / (1024**3), 2),
        "swap_percent": sm.percent,
        "disk_read_mb_s": max(0, read_mb_s),
        "disk_write_mb_s": max(0, write_mb_s),
        "net_recv_mb_s": max(0, recv_mb_s),
        "net_sent_mb_s": max(0, sent_mb_s),
        "gpu": gpu,
    }


def inspect_local_path(target: str) -> dict:
    p = Path(target)
    if not p.exists():
        return {"path": target, "exists": False, "note": "File or folder no longer exists on disk (already deleted or moved)."}
    try:
        st = p.stat()
        is_dir = p.is_dir()
        children = []
        if is_dir:
            try:
                entries = list(os.scandir(target))
                for e in entries[:80]:
                    try:
                        est = e.stat(follow_symlinks=False)
                        children.append({
                            "name": e.name,
                            "path": e.path,
                            "is_dir": e.is_dir(follow_symlinks=False),
                            "size_bytes": est.st_size if not e.is_dir(follow_symlinks=False) else 0,
                            "mtime": datetime.fromtimestamp(est.st_mtime, tz=timezone.utc).isoformat(),
                        })
                    except OSError:
                        continue
                children.sort(key=lambda x: (not x["is_dir"], -x["size_bytes"], x["name"].lower()))
            except PermissionError:
                pass
        return {
            "path": str(p),
            "name": p.name or str(p),
            "parent": str(p.parent) if p.parent != p else None,
            "exists": True,
            "is_dir": is_dir,
            "size_bytes": st.st_size,
            "size_mb": round(st.st_size / (1024**2), 2),
            "mtime": datetime.fromtimestamp(st.st_mtime, tz=timezone.utc).isoformat(),
            "ctime": datetime.fromtimestamp(st.st_ctime, tz=timezone.utc).isoformat(),
            "children": children[:50],
        }
    except Exception as e:
        return {"path": target, "exists": True, "error": str(e)}


def send_to_recycle_bin(paths: list[str]) -> dict:
    """Safely moves user-confirmed files to Windows Recycle Bin (never permanent delete, blocks system dirs)."""
    results = []
    freed_bytes = 0
    for raw_p in paths:
        p = str(raw_p).strip()
        pl = p.lower()
        if any(pl == r or pl.startswith(r + "\\") for r in PROTECTED_ROOTS):
            results.append({"path": p, "ok": False, "error": "Blocked: protected system path"})
            continue
        if not os.path.exists(p):
            results.append({"path": p, "ok": False, "error": "Already deleted / does not exist"})
            continue
        sz = os.path.getsize(p) if os.path.isfile(p) else 0
        escaped = p.replace("'", "''")
        if os.path.isfile(p):
            ps = (
                "Add-Type -AssemblyName Microsoft.VisualBasic; "
                f"[Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{escaped}', 'OnlyErrorDialogs', 'SendToRecycleBin')"
            )
        else:
            ps = (
                "Add-Type -AssemblyName Microsoft.VisualBasic; "
                f"[Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory('{escaped}', 'OnlyErrorDialogs', 'SendToRecycleBin')"
            )
        r = subprocess.run(["powershell", "-NoProfile", "-Command", ps], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=20)
        if r.returncode == 0 and not os.path.exists(p):
            freed_bytes += sz
            results.append({"path": p, "ok": True, "freed_mb": round(sz / (1024**2), 2)})
        else:
            results.append({"path": p, "ok": False, "error": (r.stderr or "Recycle failed").strip()[:160]})
    return {
        "moved_count": sum(1 for r in results if r["ok"]),
        "failed_count": sum(1 for r in results if not r["ok"]),
        "freed_mb": round(freed_bytes / (1024**2), 2),
        "results": results,
    }


def run_rescan_bg(category: str):
    with scan_lock:
        scan_state["running"] = True
        scan_state["category"] = category
        scan_state["started_at"] = time.time()
        scan_state["finished_at"] = None
        scan_state["last_exit_code"] = None
        scan_state["log_tail"] = [f"Starting Rust-accelerated read-only rescan: {category}..."]

    try:
        proc = subprocess.Popen(
            [sys.executable, str(ENGINE_DIR / "run_audit.py"), category],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        for line in proc.stdout:
            with scan_lock:
                scan_state["log_tail"].append(line.strip())
                scan_state["log_tail"] = scan_state["log_tail"][-40:]
        rc = proc.wait()
    except Exception as e:
        rc = -1
        with scan_lock:
            scan_state["log_tail"].append(f"Error: {e}")

    with scan_lock:
        scan_state["running"] = False
        scan_state["finished_at"] = time.time()
        scan_state["last_exit_code"] = rc


class AtlasHandler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def _send_json(self, data, status=200):
        body = json.dumps(data).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "Content-Type")
        self.end_headers()
        self.wfile.write(body)

    def do_OPTIONS(self):
        self.send_response(204)
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "Content-Type")
        self.end_headers()

    def do_GET(self):
        parsed = urlparse(self.path)
        path = parsed.path

        if path == "/api/health":
            return self._send_json({"status": "ok", "host": HOST, "port": PORT})

        if path == "/api/live-telemetry":
            return self._send_json(get_live_telemetry())

        if path == "/api/bundle":
            bundle = {}
            for ds in DATASETS:
                fp = DATA_DIR / f"{ds}.json"
                if fp.exists():
                    try:
                        bundle[ds] = json.loads(fp.read_text(encoding="utf-8"))
                    except Exception:
                        bundle[ds] = {}
                else:
                    bundle[ds] = {}
            return self._send_json(bundle)

        if path.startswith("/api/data/"):
            name = path[len("/api/data/"):].strip("/")
            if name not in DATASETS:
                return self._send_json({"error": "Unknown dataset"}, 404)
            fp = DATA_DIR / f"{name}.json"
            if not fp.exists():
                return self._send_json({"error": "Dataset not yet generated"}, 404)
            return self._send_json(json.loads(fp.read_text(encoding="utf-8")))

        if path == "/api/rescan/status":
            with scan_lock:
                return self._send_json(dict(scan_state))

        if DIST_DIR.exists():
            rel = path.lstrip("/") or "index.html"
            target = (DIST_DIR / rel).resolve()
            if not str(target).startswith(str(DIST_DIR.resolve())) or not target.is_file():
                target = DIST_DIR / "index.html"
            if target.is_file():
                ctype, _ = mimetypes.guess_type(str(target))
                data = target.read_bytes()
                self.send_response(200)
                self.send_header("Content-Type", ctype or "application/octet-stream")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
                return

        self._send_json({"message": "ATLAS API running."}, 200)

    def do_POST(self):
        parsed = urlparse(self.path)
        path = parsed.path
        length = int(self.headers.get("Content-Length", 0) or 0)
        body_raw = self.rfile.read(length) if length > 0 else b"{}"
        try:
            payload = json.loads(body_raw.decode("utf-8"))
        except Exception:
            payload = {}

        if path.startswith("/api/rescan/"):
            cat = path[len("/api/rescan/"):].strip("/")
            allowed = {"all", "tools", "system", "storage", "git", "software", "classify"}
            if cat not in allowed:
                return self._send_json({"error": f"Invalid category: {cat}"}, 400)
            with scan_lock:
                if scan_state["running"]:
                    return self._send_json({"error": "A scan is already in progress", "state": dict(scan_state)}, 409)
            t = threading.Thread(target=run_rescan_bg, args=(cat,), daemon=True)
            t.start()
            return self._send_json({"started": True, "category": cat})

        if path == "/api/inspect-path":
            target = str(payload.get("path") or "").strip()
            if not target:
                return self._send_json({"error": "Missing path"}, 400)
            return self._send_json(inspect_local_path(target))

        if path == "/api/verify-paths":
            paths = payload.get("paths") or []
            status_map = {str(p): os.path.exists(str(p)) for p in paths[:200]}
            return self._send_json({"exists": status_map})

        if path == "/api/recycle":
            if payload.get("confirmed") is not True:
                return self._send_json({"error": "Explicit user confirmation required"}, 400)
            paths = payload.get("paths") or []
            if not paths:
                return self._send_json({"error": "No paths provided"}, 400)
            res = send_to_recycle_bin(paths[:100])
            recycled_ok = [r["path"] for r in res.get("results", []) if r.get("ok") and r.get("path")]
            if recycled_ok:
                try:
                    res["sync"] = sync_after_recycle(recycled_ok)
                except Exception:
                    pass
            return self._send_json(res)

        if path == "/api/section-prompt/plan":
            section = str(payload.get("section") or "command").strip()
            prompt_text = str(payload.get("prompt") or "").strip()
            if not RUST_ACTION_BIN.exists():
                return self._send_json({"error": "Rust atlas_action.exe not compiled yet"}, 500)
            try:
                r = subprocess.run(
                    [str(RUST_ACTION_BIN), "plan", section, prompt_text],
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8", timeout=30,
                )
                if r.returncode != 0:
                    return self._send_json({"error": r.stderr or "Rust planner failed"}, 500)
                return self._send_json(json.loads(r.stdout))
            except Exception as e:
                return self._send_json({"error": str(e)}, 500)

        if path == "/api/section-prompt/execute":
            if payload.get("confirmed") is not True:
                return self._send_json({"error": "Explicit user confirmation required"}, 400)
            items = payload.get("items") or []
            if not items:
                return self._send_json({"error": "No items selected"}, 400)
            if not RUST_ACTION_BIN.exists():
                return self._send_json({"error": "Rust atlas_action.exe not compiled yet"}, 500)
            try:
                tmp_file = DATA_DIR / "_rust_exec_queue.json"
                tmp_file.write_text(json.dumps(items), encoding="utf-8")
                r = subprocess.run(
                    [str(RUST_ACTION_BIN), "execute", str(tmp_file)],
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8", timeout=120,
                )
                tmp_file.unlink(missing_ok=True)
                if r.returncode != 0:
                    return self._send_json({"error": r.stderr or "Rust executor failed"}, 500)
                exec_res = json.loads(r.stdout)
                recycled_ok = [
                    entry["target"]
                    for entry in exec_res.get("logs", [])
                    if isinstance(entry, dict) and entry.get("ok") and entry.get("target")
                ]
                if recycled_ok:
                    try:
                        exec_res["sync"] = sync_after_recycle(recycled_ok)
                    except Exception:
                        pass
                return self._send_json(exec_res)
            except Exception as e:
                return self._send_json({"error": str(e)}, 500)

        if path == "/api/open-folder":
            target_path = str(payload.get("path") or "").strip()
            if not target_path or not os.path.exists(target_path):
                return self._send_json({"error": "Path does not exist"}, 404)
            try:
                if os.path.isfile(target_path):
                    subprocess.Popen(["explorer.exe", f"/select,{target_path}"])
                else:
                    subprocess.Popen(["explorer.exe", target_path])
                return self._send_json({"opened": True, "path": target_path})
            except Exception as e:
                return self._send_json({"error": str(e)}, 500)

        return self._send_json({"error": "Not found"}, 404)


def main():
    print(f"ATLAS Intelligence Center listening on http://{HOST}:{PORT} (localhost only)")
    server = ThreadingHTTPServer((HOST, PORT), AtlasHandler)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        server.server_close()


if __name__ == "__main__":
    main()

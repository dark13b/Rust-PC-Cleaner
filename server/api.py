"""ATLAS — Localhost-Only Interactive API & Static Dashboard Server (127.0.0.1:8742)"""
import json
import mimetypes
import os
import subprocess
import sys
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
_prev_io = {"t": time.time(), "disk": psutil.disk_io_counters(), "net": psutil.net_io_counters()}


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
            return self._send_json(send_to_recycle_bin(paths[:100]))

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
                return self._send_json(json.loads(r.stdout))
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

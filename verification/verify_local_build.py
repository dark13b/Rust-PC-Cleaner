"""Offline ATLAS package rehearsal. Only pass a trusted local build and its own checksum."""
from __future__ import annotations

import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time
import tomllib

ROOT = Path(__file__).resolve().parents[1]


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(file: Path) -> str:
    with file.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check_metadata(exe: Path) -> str:
    version = tomllib.loads((ROOT / "rust-scanner/Cargo.toml").read_text("utf-8"))["package"]["version"]
    dashboard = json.loads((ROOT / "dashboard/package.json").read_text("utf-8"))
    scoop = json.loads((ROOT / "packaging/scoop/atlas.json").read_text("utf-8"))
    require(version == dashboard["version"] == scoop["version"], "Rust, dashboard and Scoop versions disagree")
    wg = ROOT / "packaging/winget/manifests/d/dark13b/ATLAS" / version
    raw = (wg / "dark13b.ATLAS.installer.yaml").read_text("utf-8")
    fields = dict(re.findall(r"^\s*(PackageVersion|InstallerSha256|InstallerUrl|InstallerType):\s*(\S+)", raw, re.M))
    arch = scoop["architecture"]["64bit"]
    require(fields["PackageVersion"] == version and fields["InstallerType"] == "portable", "WinGet metadata differs")
    require(fields["InstallerUrl"] == arch["url"] and arch["url"].endswith(f"/v{version}/atlas-windows-x64.exe"),
            "Manifest URLs disagree")
    require(re.fullmatch("[a-fA-F0-9]{64}", arch["hash"]) and arch["hash"].lower() == fields["InstallerSha256"].lower(),
            "Public manifest digests disagree")
    # Public manifests point to the published version, distinct from this unpublished rebuild.
    hashes = exe.with_name("SHA256SUMS.txt").read_text("utf-8-sig").splitlines()
    rows = [row.split() for row in hashes if row.strip()]
    expected = [parts[0].lower() for parts in rows if len(parts) == 2 and parts[1].lstrip("*") == exe.name]
    require(expected == [digest(exe)], "Local checksum missing, ambiguous or mismatched")
    print(f"Verified ATLAS {version} metadata and the separate local checksum.")
    return version


def api(address, path):
    conn = http.client.HTTPConnection(*address, timeout=4)
    try:
        conn.request("GET", path)
        response = conn.getresponse()
        require(response.status == 200, f"{path}: HTTP {response.status}")
        return response.read(), response.headers
    finally:
        conn.close()


def check_http(exe: Path, version: str, data: Path, env, assets: Path | None):
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        addr = probe.getsockname()
    cmd = [str(exe), "--no-browser", "--port", str(addr[1])]
    proc = subprocess.Popen(cmd, env=env, cwd=data, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 30
        while True:
            require(proc.poll() is None, "Local process exited before health check")
            try:
                status = json.loads(api(addr, "/api/health")[0])
                break
            except (OSError, http.client.HTTPException):
                if time.monotonic() > deadline:
                    raise TimeoutError("Timed out waiting for ATLAS")
                time.sleep(.1)
        require(status.get("status") == "ok", "Unhealthy ATLAS process")
        require(status.get("version", version) == version, "Unexpected server version")
        page, headers = api(addr, "/")
        # The launcher exchanges a single-use fragment for a session cookie. A new
        # unauthenticated connection must receive only an empty token placeholder.
        require(re.findall(rb'<meta name="atlas-token" content="([^"]*)"', page) == [b""],
                "Anonymous dashboard must have exactly one empty session token")
        guest = http.client.HTTPConnection(*addr, timeout=4)
        try:
            guest.request("GET", "/api/overview")
            require(guest.getresponse().status == 401, "Anonymous overview must require authentication")
        finally:
            guest.close()
        require("content-security-policy" in headers, "No dashboard CSP")
        paths = set(re.findall(r'(?:href|src)="(/assets/[\w.-]+\.(?:js|css))"', page.decode("utf-8")))
        require({Path(path).suffix for path in paths} == {".js", ".css"}, "No embedded JS or CSS entry")
        if assets:
            for file in (assets / "assets").iterdir():
                if file.suffix in (".js", ".css"):
                    paths.add("/assets/" + file.name)
        for path in sorted(paths):
            payload, meta = api(addr, path)
            require(payload and "text/html" not in meta.get("Content-Type", ""), f"Not an asset: {path}")
            if assets:
                require(payload == (assets / path.lstrip("/")).read_bytes(), f"Content mismatch: {path}")
        print(f"Loopback startup, health, guest access checks, CSP and {len(paths)} embedded assets passed.")
    finally:
        if proc.poll() is None:
            proc.terminate()  # Only this script's private rehearsal process.
        proc.wait(timeout=10)


def check_cli(exe: Path, env: dict[str, str], data: Path):
    def run(args, stdin=""):
        res = subprocess.run([str(exe), *args], input=stdin, capture_output=True, encoding="utf-8",
                             env=env, cwd=data, timeout=30)
        require(not res.returncode, f"{args[0]} exited with {res.returncode}")
        return res.stdout

    summary = json.loads(run(["status", "--json"]))
    require(isinstance(summary, dict) and not summary.get("error"), "Invalid CLI status")
    init = {"protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": {"name": "atlas-offline-check", "version": "1"}}
    messages = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": init},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}},
    ]
    replies = run(["mcp"], "".join(json.dumps(item) + "\n" for item in messages))
    results = {item["id"]: item.get("result", {}) for item in map(json.loads, replies.splitlines()) if "id" in item}
    require("serverInfo" in results[1], "MCP initialization failed")
    tools = results[2].get("tools")
    require(isinstance(tools, list) and tools and all(item.get("name") for item in tools), "No MCP tool names")
    print(f"Read-only CLI status and MCP discovery passed ({len(tools)} tools).")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path, help="Local ATLAS binary next to its SHA256SUMS.txt")
    parser.add_argument("--assets", type=Path, help="Optional Vite output directory for byte comparison")
    args = parser.parse_args()
    exe = args.executable.resolve(strict=True)
    version = check_metadata(exe)
    with tempfile.TemporaryDirectory(prefix="atlas-rehearsal-") as scratch:
        data = Path(scratch)
        (data / "summary.json").write_text("{}", encoding="utf-8")
        env = dict(os.environ, ATLAS_DATA_DIR=str(data), ATLAS_LIVE_INDEX="0")
        check_cli(exe, env, data)
        check_http(exe, version, data, env, args.assets)
    print("ATLAS local build verified")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.SubprocessError, http.client.HTTPException) as exc:
        print(f"Validation failed: {exc}", file=sys.stderr)
        raise SystemExit(1)

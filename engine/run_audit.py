"""ATLAS Audit Engine — Master Orchestrator (uses Rust atlas-scanner.exe for storage/duplicates!)"""
import subprocess
import sys
from pathlib import Path

ENGINE_DIR = Path(__file__).resolve().parent
BASE_DIR = ENGINE_DIR.parent
RUST_BIN = BASE_DIR / "rust-scanner" / "target" / "release" / "atlas-scanner.exe"

MODULES = {
    "tools": "01_tools_registry.py",
    "system": "02_system_hardware.py",
    "storage": "03_storage_files.py",
    "git": "04_git_dev_audit.py",
    "software": "05_software_os_security.py",
    "classify": "06_classify_and_plan.py",
}


def run_module(key: str) -> int:
    if key == "storage" and RUST_BIN.exists():
        print(f"=== Running ATLAS Rust Scanner: {RUST_BIN.name} ===", flush=True)
        p = subprocess.run([str(RUST_BIN)])
        return p.returncode
    script = ENGINE_DIR / MODULES[key]
    print(f"=== Running ATLAS module: {key} ({script.name}) ===", flush=True)
    p = subprocess.run([sys.executable, str(script)])
    return p.returncode


def main():
    args = sys.argv[1:]
    if not args or "all" in args:
        order = ["tools", "system", "storage", "git", "software", "classify"]
    else:
        order = [a for a in args if a in MODULES]
        if "classify" not in order:
            order.append("classify")

    for k in order:
        rc = run_module(k)
        if rc != 0:
            print(f"[WARN] Module {k} exited with code {rc}", flush=True)


if __name__ == "__main__":
    main()

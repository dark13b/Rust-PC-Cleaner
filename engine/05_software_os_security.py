"""ATLAS Audit Engine — Module 05: Installed Software, Operating System Health & Security/Privacy Audit"""
import json
import os
import subprocess
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent.parent
DATA_DIR = BASE_DIR / "data"
DATA_DIR.mkdir(parents=True, exist_ok=True)


def run_ps_json(ps_script: str, timeout: int = 45):
    try:
        full = "$ErrorActionPreference='SilentlyContinue'; " + ps_script
        out = subprocess.check_output(
            ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", full],
            stderr=subprocess.PIPE,
            text=True,
            timeout=timeout,
        )
        out = out.strip()
        if not out:
            return None
        return json.loads(out)
    except Exception as e:
        return {"_error": str(e)}


def collect_applications():
    now = datetime.now(timezone.utc).isoformat()
    ps = r"""
$paths = @(
    'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'
)
$apps = Get-ItemProperty $paths | Where-Object { $_.DisplayName } | Select-Object DisplayName, DisplayVersion, Publisher, InstallDate, InstallLocation, EstimatedSize
$startup = @(Get-CimInstance Win32_StartupCommand | Select-Object Name, Command, Location, User)
$runHKCU = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$runHKLM = Get-ItemProperty 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Run'
$runList = @()
foreach ($src in @(@{scope='HKCU'; obj=$runHKCU}, @{scope='HKLM'; obj=$runHKLM})) {
    if ($src.obj) {
        $src.obj.PSObject.Properties | Where-Object { $_.Name -notlike 'PS*' } | ForEach-Object {
            $runList += [PSCustomObject]@{ Scope=$src.scope; Name=$_.Name; Command=$_.Value }
        }
    }
}
[PSCustomObject]@{ apps=@($apps); startup_cim=$startup; startup_run=$runList } | ConvertTo-Json -Depth 4 -Compress
"""
    raw = run_ps_json(ps, timeout=45)
    if not isinstance(raw, dict) or "_error" in raw:
        raw = {}

    # Deduplicate by (DisplayName, DisplayVersion)
    seen = set()
    apps = []
    for a in (raw.get("apps") or []):
        name = (a.get("DisplayName") or "").strip()
        ver = (a.get("DisplayVersion") or "").strip()
        if not name or (name.lower(), ver.lower()) in seen:
            continue
        seen.add((name.lower(), ver.lower()))
        est_kb = a.get("EstimatedSize")
        size_mb = round(est_kb / 1024.0, 2) if isinstance(est_kb, (int, float)) and est_kb > 0 else None
        apps.append({
            "name": name,
            "version": ver or "unknown",
            "publisher": (a.get("Publisher") or "Unknown").strip(),
            "install_date": a.get("InstallDate") or None,
            "install_location": a.get("InstallLocation") or None,
            "estimated_size_mb": size_mb,
            "usage_status": "Usage tracking unavailable (Windows does not expose reliable last-used per Win32 app)",
        })
    apps.sort(key=lambda x: x["estimated_size_mb"] or 0, reverse=True)

    # Detect overlapping / similar functional categories
    overlaps = []
    groups_check = {
        "Web Browsers": ["chrome", "edge", "firefox", "brave", "opera", "vivaldi", "arc"],
        "Code Editors / IDEs": ["visual studio code", "cursor", "antigravity", "pycharm", "intellij", "sublime", "notepad++", "windsurf"],
        "Python Installations": ["python 3."],
        "Node / JS Runtimes": ["node.js", "bun", "deno"],
        "Archive Utilities": ["7-zip", "winrar", "peazip", "bandizip"],
        "Media Players": ["vlc", "potplayer", "mpv", "mpc-hc"],
    }
    for cat, kws in groups_check.items():
        matched = [a["name"] for a in apps if any(k in a["name"].lower() for k in kws)]
        if len(matched) >= 2:
            overlaps.append({"category": cat, "count": len(matched), "apps": matched[:12]})

    # Read-only winget upgrade check (quick timeout)
    updates_available = []
    winget_note = "Checked via winget upgrade"
    try:
        p = subprocess.run(
            ["winget", "upgrade", "--include-unknown", "--accept-source-agreements"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=25,
        )
        lines = [l for l in p.stdout.splitlines() if l.strip()]
        sep_idx = next((i for i, l in enumerate(lines) if set(l.strip()) <= {"-", " "}), -1)
        if sep_idx >= 0:
            for l in lines[sep_idx + 1:]:
                if "upgrades available" in l.lower() or "explicit targeting" in l.lower():
                    continue
                parts = l.split()
                if len(parts) >= 4:
                    updates_available.append({
                        "raw": l[:140],
                        "name": " ".join(parts[:-3])[:60],
                        "available_version": parts[-2],
                    })
    except Exception as e:
        winget_note = f"winget upgrade check timed out or unavailable: {e}"

    return {
        "generated_at": now,
        "summary": {
            "total_installed_apps": len(apps),
            "startup_entries_count": len(raw.get("startup_run") or []) + len(raw.get("startup_cim") or []),
            "overlapping_categories_count": len(overlaps),
            "updates_available_count": len(updates_available),
        },
        "applications": apps,
        "startup_run_keys": raw.get("startup_run") or [],
        "startup_cim": raw.get("startup_cim") or [],
        "overlapping_software": overlaps,
        "updates_available": updates_available[:50],
        "winget_note": winget_note,
    }


def collect_os_health():
    now = datetime.now(timezone.utc).isoformat()
    limitations = []

    ps = r"""
$since = (Get-Date).AddDays(-30)
$sysErr = @(Get-WinEvent -FilterHashtable @{LogName='System'; Level=1,2; StartTime=$since} -MaxEvents 250 | Select-Object TimeCreated, Id, ProviderName, LevelDisplayName, Message)
$appErr = @(Get-WinEvent -FilterHashtable @{LogName='Application'; Level=1,2; StartTime=$since} -MaxEvents 250 | Select-Object TimeCreated, Id, ProviderName, LevelDisplayName, Message)
$shutdowns = @(Get-WinEvent -FilterHashtable @{LogName='System'; Id=41,6008,1001; StartTime=$since} -MaxEvents 30 | Select-Object TimeCreated, Id, ProviderName, Message)
$diskErr = @(Get-WinEvent -FilterHashtable @{LogName='System'; ProviderName='disk','ntfs','stornvme','volsnap'; Level=1,2,3; StartTime=$since} -MaxEvents 50 | Select-Object TimeCreated, Id, ProviderName, LevelDisplayName, Message)
$hotfix = @(Get-HotFix | Sort-Object InstalledOn -Descending | Select-Object -First 10 HotFixID, Description, InstalledOn)
$rel = @(Get-CimInstance Win32_ReliabilityRecords | Select-Object -First 40 TimeGenerated, SourceName, ProductName, EventIdentifier, Message)
$tasks = @(Get-ScheduledTask | Where-Object { $_.TaskPath -notlike '\Microsoft\*' -and $_.State -ne 'Disabled' } | Select-Object TaskName, TaskPath, State, Author)
$failedSvc = @(Get-CimInstance Win32_Service | Where-Object { $_.StartMode -eq 'Auto' -and $_.State -ne 'Running' } | Select-Object Name, DisplayName, State, StartMode, PathName)
[PSCustomObject]@{
    sys_errors=$sysErr
    app_errors=$appErr
    unexpected_shutdowns=$shutdowns
    disk_events=$diskErr
    hotfixes=$hotfix
    reliability=$rel
    non_ms_tasks=$tasks
    stopped_auto_services=$failedSvc
} | ConvertTo-Json -Depth 4 -Compress
"""
    raw = run_ps_json(ps, timeout=60)
    if not isinstance(raw, dict) or "_error" in raw:
        limitations.append(f"OS Event/CIM query partial: {raw}")
        raw = {}

    # Check BSOD minidumps (read-only)
    minidumps = []
    md_dir = Path(r"C:\Windows\Minidump")
    if md_dir.exists():
        try:
            for f in md_dir.iterdir():
                if f.is_file():
                    st = f.stat()
                    minidumps.append({
                        "name": f.name,
                        "size_kb": round(st.st_size / 1024, 1),
                        "mtime": datetime.fromtimestamp(st.st_mtime, tz=timezone.utc).isoformat(),
                    })
        except PermissionError:
            limitations.append("C:\\Windows\\Minidump requires Administrator privileges to list")

    # Note DISM / SFC / System Restore limitations without Admin
    limitations.append("DISM /CheckHealth, SFC /VerifyOnly, and VSS System Restore shadow storage require Administrator privileges; skipped to stay strictly non-elevated and read-only.")

    # Group recurring System & Application errors by (ProviderName, Id)
    def group_events(events):
        counter = Counter()
        samples = {}
        for ev in (events or []):
            key = (ev.get("ProviderName") or "Unknown", ev.get("Id") or 0)
            counter[key] += 1
            if key not in samples:
                samples[key] = (ev.get("Message") or "")[:240]
        return [
            {"provider": k[0], "event_id": k[1], "count_30d": cnt, "sample_message": samples[k]}
            for k, cnt in counter.most_common(15)
        ]

    sys_grouped = group_events(raw.get("sys_errors"))
    app_grouped = group_events(raw.get("app_errors"))
    shutdowns = raw.get("unexpected_shutdowns") or []
    disk_events = raw.get("disk_events") or []

    issues = []
    if shutdowns:
        kp41 = [s for s in shutdowns if s.get("Id") == 41]
        if kp41:
            issues.append({
                "title": f"{len(kp41)} Unexpected Shutdown / Kernel-Power (Event 41) in last 30 days",
                "severity": "High" if len(kp41) >= 3 else "Medium",
                "frequency": f"{len(kp41)} times in 30d",
                "evidence": (kp41[0].get("Message") or "")[:200],
                "likely_cause": "Hard power loss, forced shutdown, thermal trip, or driver/power-state crash",
                "recommendation": "Review power delivery, sleep/hibernate drivers, and minidumps if BSODs occurred.",
                "risk": "Low (diagnostic review)",
            })
    if minidumps:
        issues.append({
            "title": f"{len(minidumps)} BSOD Minidump file(s) present in C:\\Windows\\Minidump",
            "severity": "High",
            "frequency": f"{len(minidumps)} dump(s)",
            "evidence": ", ".join(m["name"] for m in minidumps[:5]),
            "likely_cause": "Kernel-mode driver crash or hardware instability",
            "recommendation": "Analyze latest minidump with WinDbg to pinpoint faulting driver.",
            "risk": "Low",
        })
    if disk_events:
        issues.append({
            "title": f"{len(disk_events)} Disk/NTFS/NVMe warning or error event(s) in last 30 days",
            "severity": "High" if any(e.get("LevelDisplayName") in ("Error", "Critical") for e in disk_events) else "Medium",
            "frequency": f"{len(disk_events)} events in 30d",
            "evidence": (disk_events[0].get("Message") or "")[:200],
            "likely_cause": "Storage controller timeout, dirty filesystem, or drive wear",
            "recommendation": "Back up important data and run read-only chkdsk scan when convenient.",
            "risk": "Low",
        })
    for sg in sys_grouped[:3]:
        if sg["count_30d"] >= 10:
            issues.append({
                "title": f"Recurring System Error: {sg['provider']} (Event {sg['event_id']})",
                "severity": "Medium",
                "frequency": f"{sg['count_30d']} times in 30d",
                "evidence": sg["sample_message"],
                "likely_cause": "Failing background service, driver mismatch, or DCOM/network timeout",
                "recommendation": "Inspect service/driver associated with this provider and update if outdated.",
                "risk": "Low",
            })

    return {
        "generated_at": now,
        "summary": {
            "system_errors_30d": len(raw.get("sys_errors") or []),
            "application_errors_30d": len(raw.get("app_errors") or []),
            "unexpected_shutdowns_30d": len(shutdowns),
            "disk_events_30d": len(disk_events),
            "bsod_minidumps_count": len(minidumps),
            "non_ms_scheduled_tasks_count": len(raw.get("non_ms_tasks") or []),
            "stopped_auto_services_count": len(raw.get("stopped_auto_services") or []),
            "confirmed_issues_count": len(issues),
        },
        "system_errors_grouped": sys_grouped,
        "app_errors_grouped": app_grouped,
        "unexpected_shutdowns": shutdowns[:15],
        "disk_events": disk_events[:15],
        "minidumps": minidumps,
        "recent_hotfixes": raw.get("hotfixes") or [],
        "reliability_records": (raw.get("reliability") or [])[:25],
        "non_ms_scheduled_tasks": (raw.get("non_ms_tasks") or [])[:40],
        "stopped_auto_services": (raw.get("stopped_auto_services") or [])[:25],
        "issues": issues,
        "limitations": limitations,
    }


def collect_security():
    now = datetime.now(timezone.utc).isoformat()
    limitations = []

    ps = r"""
$def = Get-MpComputerStatus | Select-Object AntivirusEnabled, RealTimeProtectionEnabled, AntivirusSignatureLastUpdated, QuickScanAge, FullScanAge, AntispywareEnabled, BehaviorMonitorEnabled, IoavProtectionEnabled
$fw = @(Get-NetFirewallProfile | Select-Object Name, Enabled, DefaultInboundAction, DefaultOutboundAction)
$tpm = Get-Tpm | Select-Object TpmPresent, TpmReady, TpmEnabled, TpmActivated
$ports = @(Get-NetTCPConnection -State Listen | Select-Object LocalAddress, LocalPort, OwningProcess)
$procMap = @{}
Get-Process | ForEach-Object { $procMap[$_.Id] = $_.ProcessName }
$portsEnriched = $ports | ForEach-Object {
    [PSCustomObject]@{
        LocalAddress = $_.LocalAddress
        LocalPort = $_.LocalPort
        PID = $_.OwningProcess
        ProcessName = $procMap[$_.OwningProcess]
    }
}
$certs = @(Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.NotAfter -lt (Get-Date) } | Select-Object Subject, NotAfter, Thumbprint)
[PSCustomObject]@{
    defender=$def
    firewall=$fw
    tpm=$tpm
    listening_ports=@($portsEnriched)
    expired_user_certs=$certs
} | ConvertTo-Json -Depth 4 -Compress
"""
    raw = run_ps_json(ps, timeout=35)
    if not isinstance(raw, dict) or "_error" in raw:
        limitations.append(f"Security CIM/PowerShell query partial: {raw}")
        raw = {}

    # Secure Boot & BitLocker require admin on Windows; check safely without failing
    secure_boot_status = "Unavailable (requires Administrator privileges)"
    bitlocker_status = "Unavailable (requires Administrator privileges)"
    try:
        sb = subprocess.run(["powershell", "-NoProfile", "-Command", "Confirm-SecureBootUEFI"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=8)
        if sb.returncode == 0 and sb.stdout.strip():
            secure_boot_status = sb.stdout.strip()
        else:
            limitations.append("Confirm-SecureBootUEFI requires Administrator privileges")
    except Exception:
        limitations.append("Secure Boot status check unavailable")

    try:
        bl = subprocess.run(["manage-bde", "-status"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=8)
        if bl.returncode == 0 and "Protection Status" in bl.stdout:
            bitlocker_status = "Verified"
        else:
            limitations.append("BitLocker status (manage-bde) requires Administrator privileges")
    except Exception:
        limitations.append("BitLocker status check unavailable")

    # Analyze listening ports (flag 0.0.0.0 / :: exposed dev servers)
    ports = raw.get("listening_ports") or []
    dev_proc_names = {"node", "python", "python3", "uvicorn", "ruby", "java", "go", "bun", "deno", "postgres", "mysqld", "mongod", "redis-server"}
    exposed_dev_ports = []
    unique_ports = []
    seen_p = set()
    for p in ports:
        key = (p.get("LocalAddress"), p.get("LocalPort"), p.get("ProcessName"))
        if key in seen_p:
            continue
        seen_p.add(key)
        unique_ports.append(p)
        addr = p.get("LocalAddress") or ""
        pname = (p.get("ProcessName") or "").lower()
        if addr in ("0.0.0.0", "::") and pname in dev_proc_names:
            exposed_dev_ports.append(p)

    # Check presence ONLY of common local sensitive credential stores (NEVER read contents!)
    home = Path(os.path.expanduser("~"))
    cred_locations = []
    for rel, desc in [
        (".ssh", "SSH keys directory"),
        (".aws", "AWS CLI credentials directory"),
        (".kube", "Kubernetes config directory"),
        (".npmrc", "npm auth config file"),
        (".pypirc", "PyPI auth config file"),
        (".git-credentials", "Plaintext Git credentials file"),
    ]:
        fp = home / rel
        if fp.exists():
            cred_locations.append({
                "path": str(fp),
                "description": desc,
                "risk": "High — Plaintext credential file; consider credential manager" if rel in (".git-credentials", ".pypirc") else "Protected — Verify file permissions and never commit/share",
            })

    issues = []
    defender = raw.get("defender") or {}
    if defender and defender.get("RealTimeProtectionEnabled") is False:
        issues.append({
            "title": "Windows Defender Real-Time Protection is OFF",
            "severity": "Critical",
            "evidence": "Get-MpComputerStatus RealTimeProtectionEnabled = False",
            "recommendation": "Re-enable Real-Time Protection immediately unless a verified third-party AV is active.",
        })
    for fw in (raw.get("firewall") or []):
        if fw.get("Enabled") is False:
            issues.append({
                "title": f"Windows Firewall profile '{fw.get('Name')}' is DISABLED",
                "severity": "High",
                "evidence": f"Get-NetFirewallProfile {fw.get('Name')} Enabled = False",
                "recommendation": "Enable the Windows Defender Firewall for all network profiles.",
            })
    if exposed_dev_ports:
        issues.append({
            "title": f"{len(exposed_dev_ports)} local development service(s) bound to all interfaces (0.0.0.0 / ::)",
            "severity": "Medium",
            "evidence": ", ".join(f"{p.get('ProcessName')}:{p.get('LocalPort')}" for p in exposed_dev_ports[:6]),
            "recommendation": "Bind local dev servers to 127.0.0.1 / localhost only.",
        })
    if any(c["path"].endswith(".git-credentials") for c in cred_locations):
        issues.append({
            "title": "Plaintext .git-credentials file detected in user home directory",
            "severity": "Medium",
            "evidence": str(home / ".git-credentials") + " (contents NOT read)",
            "recommendation": "Migrate to Git Credential Manager (Windows Credential Store) and remove plaintext file.",
        })
    expired_certs = raw.get("expired_user_certs") or []
    if expired_certs:
        issues.append({
            "title": f"{len(expired_certs)} expired personal certificate(s) in CurrentUser\\My",
            "severity": "Low",
            "evidence": ", ".join(str(c.get("Subject"))[:60] for c in expired_certs[:5]),
            "recommendation": "Review and remove obsolete expired personal certificates.",
        })

    return {
        "generated_at": now,
        "summary": {
            "antivirus_enabled": defender.get("AntivirusEnabled"),
            "realtime_protection": defender.get("RealTimeProtectionEnabled"),
            "firewall_profiles_enabled": sum(1 for f in (raw.get("firewall") or []) if f.get("Enabled")),
            "firewall_profiles_total": len(raw.get("firewall") or []),
            "secure_boot": secure_boot_status,
            "bitlocker": bitlocker_status,
            "tpm_ready": (raw.get("tpm") or {}).get("TpmReady"),
            "listening_ports_count": len(unique_ports),
            "exposed_dev_ports_count": len(exposed_dev_ports),
            "expired_certs_count": len(expired_certs),
            "issues_count": len(issues),
        },
        "defender": defender,
        "firewall": raw.get("firewall") or [],
        "tpm": raw.get("tpm") or {},
        "listening_ports": sorted(unique_ports, key=lambda x: x.get("LocalPort") or 0)[:80],
        "exposed_dev_ports": exposed_dev_ports,
        "expired_user_certs": expired_certs,
        "protected_credential_locations": cred_locations,
        "issues": issues,
        "limitations": limitations,
    }


def main():
    print("[*] Auditing Installed Applications & Startup Entries...")
    apps = collect_applications()
    (DATA_DIR / "applications.json").write_text(json.dumps(apps, indent=2), encoding="utf-8")
    print(f"[OK] applications.json ({apps['summary']['total_installed_apps']} apps, {apps['summary']['updates_available_count']} winget updates)")

    print("[*] Auditing Windows OS Health & Event Logs...")
    os_h = collect_os_health()
    (DATA_DIR / "os_health.json").write_text(json.dumps(os_h, indent=2), encoding="utf-8")
    print(f"[OK] os_health.json ({os_h['summary']['system_errors_30d']} sys errors, {os_h['summary']['confirmed_issues_count']} issues)")

    print("[*] Auditing Security & Privacy Posture...")
    sec = collect_security()
    (DATA_DIR / "security.json").write_text(json.dumps(sec, indent=2), encoding="utf-8")
    print(f"[OK] security.json ({sec['summary']['issues_count']} issues, {sec['summary']['listening_ports_count']} listening ports)")


if __name__ == "__main__":
    main()

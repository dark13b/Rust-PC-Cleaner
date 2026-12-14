"""ATLAS Audit Engine — Module 02: System Inventory, Hardware Diagnostics & Multi-Sample Performance"""
import json
import os
import platform
import subprocess
import time
from datetime import datetime, timezone
from pathlib import Path
import psutil

BASE_DIR = Path(__file__).resolve().parent.parent
DATA_DIR = BASE_DIR / "data"
DATA_DIR.mkdir(parents=True, exist_ok=True)


def run_ps_json(ps_script: str, timeout: int = 30):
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


def run_cmd(cmd: list[str], timeout: int = 15) -> str:
    try:
        return subprocess.check_output(cmd, stderr=subprocess.STDOUT, text=True, timeout=timeout).strip()
    except Exception as e:
        return f"ERROR: {e}"


def collect_system_inventory():
    now = datetime.now(timezone.utc).isoformat()
    limitations = []

    ps_script = r"""
$os = Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, BuildNumber, OSArchitecture, InstallDate, LastBootUpTime, TotalVisibleMemorySize, FreePhysicalMemory, TotalVirtualMemorySize, FreeVirtualMemory
$cs = Get-CimInstance Win32_ComputerSystem | Select-Object Manufacturer, Model, SystemType, NumberOfProcessors, NumberOfLogicalProcessors, TotalPhysicalMemory, HypervisorPresent, PartOfDomain
$cpu = Get-CimInstance Win32_Processor | Select-Object Name, Manufacturer, Architecture, NumberOfCores, NumberOfLogicalProcessors, MaxClockSpeed, CurrentClockSpeed, L2CacheSize, L3CacheSize, VirtualizationFirmwareEnabled, SocketDesignation
$mb = Get-CimInstance Win32_BaseBoard | Select-Object Manufacturer, Product, Version, SerialNumber
$bios = Get-CimInstance Win32_BIOS | Select-Object Manufacturer, SMBIOSBIOSVersion, ReleaseDate, Version
$ram = @(Get-CimInstance Win32_PhysicalMemory | Select-Object BankLabel, DeviceLocator, Manufacturer, PartNumber, Capacity, Speed, ConfiguredClockSpeed, FormFactor, MemoryType, SMBIOSMemoryType)
$gpu = @(Get-CimInstance Win32_VideoController | Select-Object Name, AdapterCompatibility, DriverVersion, DriverDate, AdapterRAM, CurrentHorizontalResolution, CurrentVerticalResolution, CurrentRefreshRate, Status)
$disks = @(Get-CimInstance Win32_DiskDrive | Select-Object DeviceID, Model, InterfaceType, MediaType, Size, Partitions, SerialNumber, FirmwareRevision, Status)
$phys = @(Get-PhysicalDisk | Select-Object DeviceId, FriendlyName, MediaType, BusType, Size, HealthStatus, OperationalStatus, SpindleSpeed, FirmwareVersion)
$parts = @(Get-Partition | Select-Object DiskNumber, PartitionNumber, DriveLetter, Size, Type, IsBoot, IsActive)
$vols = @(Get-CimInstance Win32_LogicalDisk | Select-Object DeviceID, VolumeName, FileSystem, DriveType, Size, FreeSpace)
$net = @(Get-NetAdapter | Select-Object Name, InterfaceDescription, Status, LinkSpeed, MacAddress, MediaType)
$pnp = @(Get-CimInstance Win32_PnPEntity | Where-Object { $_.Status -ne 'OK' -and $_.ConfigManagerErrorCode -ne 0 } | Select-Object Name, Class, Status, ConfigManagerErrorCode)
$drivers_count = (Get-CimInstance Win32_PnPSignedDriver).Count
$power = (powercfg /getactivescheme)
$batt = @(Get-CimInstance Win32_Battery | Select-Object Name, Status, BatteryStatus, EstimatedChargeRemaining, EstimatedRunTime, DesignVoltage)

$obj = [PSCustomObject]@{
    os = $os
    computer = $cs
    cpu = $cpu
    motherboard = $mb
    bios = $bios
    ram_modules = $ram
    gpus = $gpu
    disk_drives = $disks
    physical_disks = $phys
    partitions = $parts
    logical_disks = $vols
    network_adapters = $net
    problem_devices = $pnp
    signed_drivers_count = $drivers_count
    active_power_scheme = $power
    battery_cim = $batt
}
$obj | ConvertTo-Json -Depth 5 -Compress
"""
    raw = run_ps_json(ps_script, timeout=45)
    if not isinstance(raw, dict) or "_error" in raw:
        limitations.append(f"CIM inventory query partial/failed: {raw}")
        raw = {}

    # Normalize dates & uptime
    boot_ts = psutil.boot_time()
    uptime_seconds = int(time.time() - boot_ts)
    uptime_hours = round(uptime_seconds / 3600, 2)

    # Battery health via powercfg XML (non-destructive)
    battery_health = {"present": False, "details": None, "status": "Not available"}
    batt_ps = psutil.sensors_battery()
    if batt_ps:
        battery_health["present"] = True
        battery_health["percent"] = batt_ps.percent
        battery_health["power_plugged"] = batt_ps.power_plugged
        battery_health["secsleft"] = batt_ps.secsleft if batt_ps.secsleft != psutil.POWER_TIME_UNLIMITED else -1

    # Generate battery report XML in scratch to parse design vs full charge capacity
    batt_xml = DATA_DIR / "battery_report.xml"
    try:
        subprocess.run(
            ["powercfg", "/batteryreport", "/xml", "/output", str(batt_xml)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=15,
        )
        if batt_xml.exists():
            import xml.etree.ElementTree as ET
            tree = ET.parse(batt_xml)
            root = tree.getroot()
            ns = {"b": "http://schemas.microsoft.com/battery/2012"}
            batts = []
            for b in root.findall(".//b:Battery", ns):
                design = b.findtext("b:DesignCapacity", default="", namespaces=ns)
                full = b.findtext("b:FullChargeCapacity", default="", namespaces=ns)
                cycles = b.findtext("b:CycleCount", default="", namespaces=ns)
                chem = b.findtext("b:Chemistry", default="", namespaces=ns)
                mfr = b.findtext("b:Manufacturer", default="", namespaces=ns)
                name = b.findtext("b:Id", default="", namespaces=ns)
                d_val = int(design) if design.isdigit() else None
                f_val = int(full) if full.isdigit() else None
                wear_pct = round((1 - f_val / d_val) * 100, 1) if d_val and f_val and d_val > 0 else None
                health_pct = round((f_val / d_val) * 100, 1) if d_val and f_val and d_val > 0 else None
                batts.append({
                    "id": name,
                    "manufacturer": mfr,
                    "chemistry": chem,
                    "design_capacity_mwh": d_val,
                    "full_charge_capacity_mwh": f_val,
                    "health_percent": health_pct,
                    "wear_percent": wear_pct,
                    "cycle_count": int(cycles) if cycles.isdigit() else None,
                })
            if batts:
                battery_health["present"] = True
                battery_health["batteries"] = batts
                battery_health["status"] = "Verified via powercfg"
            batt_xml.unlink(missing_ok=True)
    except Exception as e:
        limitations.append(f"Battery XML report unavailable: {e}")

    # NVIDIA GPU verified details
    nvidia_gpus = []
    nv_out = run_cmd([
        "nvidia-smi",
        "--query-gpu=name,driver_version,memory.total,memory.used,memory.free,temperature.gpu,utilization.gpu,utilization.memory,power.draw,power.limit,pstate,fan.speed",
        "--format=csv,noheader,nounits"
    ])
    if not nv_out.startswith("ERROR:"):
        for line in nv_out.splitlines():
            parts = [p.strip() for p in line.split(",")]
            if len(parts) >= 12:
                nvidia_gpus.append({
                    "name": parts[0],
                    "driver_version": parts[1],
                    "vram_total_mb": int(float(parts[2])) if parts[2].replace(".", "").isdigit() else None,
                    "vram_used_mb": int(float(parts[3])) if parts[3].replace(".", "").isdigit() else None,
                    "vram_free_mb": int(float(parts[4])) if parts[4].replace(".", "").isdigit() else None,
                    "temperature_c": float(parts[5]) if parts[5].replace(".", "").isdigit() else None,
                    "gpu_util_pct": float(parts[6]) if parts[6].replace(".", "").isdigit() else None,
                    "mem_util_pct": float(parts[7]) if parts[7].replace(".", "").isdigit() else None,
                    "power_draw_w": float(parts[8]) if parts[8].replace(".", "").isdigit() else None,
                    "power_limit_w": float(parts[9]) if parts[9].replace(".", "").isdigit() else None,
                    "pstate": parts[10],
                    "fan_speed_pct": parts[11],
                })
    else:
        limitations.append("nvidia-smi unavailable or no NVIDIA GPU detected")

    # Virtualization summary
    cs_info = raw.get("computer") or {}
    cpu_info = raw.get("cpu")
    if isinstance(cpu_info, list):
        cpu_info = cpu_info[0] if cpu_info else {}
    elif not isinstance(cpu_info, dict):
        cpu_info = {}

    inventory = {
        "generated_at": now,
        "hostname": platform.node(),
        "username": os.environ.get("USERNAME", "unknown"),
        "is_admin": False,
        "uptime_seconds": uptime_seconds,
        "uptime_hours": uptime_hours,
        "boot_time_utc": datetime.fromtimestamp(boot_ts, tz=timezone.utc).isoformat(),
        "os": raw.get("os", {}),
        "computer": cs_info,
        "cpu": cpu_info,
        "motherboard": raw.get("motherboard", {}),
        "bios": raw.get("bios", {}),
        "ram": {
            "total_gb": round(psutil.virtual_memory().total / (1024**3), 2),
            "modules": raw.get("ram_modules", []),
        },
        "gpus_cim": raw.get("gpus", []),
        "gpus_nvidia": nvidia_gpus,
        "disk_drives": raw.get("disk_drives", []),
        "physical_disks": raw.get("physical_disks", []),
        "partitions": raw.get("partitions", []),
        "logical_disks": raw.get("logical_disks", []),
        "network_adapters": raw.get("network_adapters", []),
        "problem_devices": raw.get("problem_devices", []),
        "signed_drivers_count": raw.get("signed_drivers_count", 0),
        "active_power_scheme": raw.get("active_power_scheme", ""),
        "battery": battery_health,
        "virtualization": {
            "hypervisor_present": cs_info.get("HypervisorPresent"),
            "firmware_enabled": cpu_info.get("VirtualizationFirmwareEnabled"),
        },
        "limitations": limitations,
    }
    return inventory


def collect_hardware_health(inventory: dict):
    now = datetime.now(timezone.utc).isoformat()
    limitations = []

    # Storage reliability counters (SMART/NVMe wear/temps via Windows Storage API)
    ps_smart = r"""
$res = @()
foreach ($pd in (Get-PhysicalDisk)) {
    $rc = $pd | Get-StorageReliabilityCounter
    $res += [PSCustomObject]@{
        DeviceId = $pd.DeviceId
        FriendlyName = $pd.FriendlyName
        MediaType = $pd.MediaType
        BusType = $pd.BusType
        HealthStatus = $pd.HealthStatus
        OperationalStatus = $pd.OperationalStatus
        SizeGB = [math]::Round($pd.Size / 1GB, 2)
        Temperature = $rc.Temperature
        TemperatureMax = $rc.TemperatureMax
        Wear = $rc.Wear
        ReadErrorsTotal = $rc.ReadErrorsTotal
        ReadErrorsUncorrected = $rc.ReadErrorsUncorrected
        WriteErrorsTotal = $rc.WriteErrorsTotal
        WriteErrorsUncorrected = $rc.WriteErrorsUncorrected
        PowerOnHours = $rc.PowerOnHours
        StartStopCycleCount = $rc.StartStopCycleCount
    }
}
$res | ConvertTo-Json -Depth 4 -Compress
"""
    disk_smart = run_ps_json(ps_smart, timeout=25)
    if isinstance(disk_smart, dict) and "_error" in disk_smart:
        limitations.append(f"StorageReliabilityCounter query failed: {disk_smart['_error']}")
        disk_smart = []
    elif isinstance(disk_smart, dict):
        disk_smart = [disk_smart]
    elif disk_smart is None:
        disk_smart = []
        limitations.append("StorageReliabilityCounter returned empty (may require elevated privileges for full SMART telemetry)")

    # Check if temperature / wear fields are null (common without admin)
    missing_smart_fields = [d.get("FriendlyName") for d in disk_smart if d.get("Temperature") is None and d.get("Wear") is None]
    if missing_smart_fields:
        limitations.append(
            f"Detailed SMART temperature/wear counters unavailable without Administrator privileges for: {', '.join(str(x) for x in missing_smart_fields)}"
        )

    # Thermal zones (ACPI) — often requires admin on Windows
    ps_temp = r"""
$tz = @(Get-CimInstance -Namespace root/WMI -ClassName MSAcpi_ThermalZoneTemperature | Select-Object InstanceName, CurrentTemperature)
$tz | ConvertTo-Json -Depth 3 -Compress
"""
    thermal_zones = run_ps_json(ps_temp, timeout=15)
    cpu_temp_c = None
    if isinstance(thermal_zones, dict) and "_error" in thermal_zones:
        limitations.append("CPU ACPI thermal zone temperature requires Administrator privileges on Windows")
        thermal_zones = []
    elif not thermal_zones:
        limitations.append("CPU temperature sensor not exposed to standard user session (requires Admin or vendor sensor driver)")
        thermal_zones = []
    else:
        if isinstance(thermal_zones, dict):
            thermal_zones = [thermal_zones]
        temps = []
        for z in thermal_zones:
            raw_t = z.get("CurrentTemperature")
            if isinstance(raw_t, (int, float)) and raw_t > 2000:
                temps.append(round((raw_t / 10.0) - 273.15, 1))
        if temps:
            cpu_temp_c = max(temps)

    # WHEA hardware error events (last 30 days)
    ps_whea = r"""
$since = (Get-Date).AddDays(-30)
$ev = @(Get-WinEvent -FilterHashtable @{LogName='System'; ProviderName='Microsoft-Windows-WHEA-Logger'; StartTime=$since} -MaxEvents 50 | Select-Object TimeCreated, Id, LevelDisplayName, Message)
$ev | ConvertTo-Json -Depth 3 -Compress
"""
    whea_events = run_ps_json(ps_whea, timeout=20)
    if isinstance(whea_events, dict) and "_error" in whea_events:
        whea_events = []
    elif isinstance(whea_events, dict):
        whea_events = [whea_events]
    elif whea_events is None:
        whea_events = []

    issues = []
    # Check GPU temp
    for g in inventory.get("gpus_nvidia", []):
        t = g.get("temperature_c")
        if t is not None and t >= 85:
            issues.append({
                "component": "GPU",
                "title": f"High GPU temperature ({t}°C) on {g['name']}",
                "severity": "High",
                "evidence": f"nvidia-smi reported {t}°C",
                "recommendation": "Inspect cooling fans, thermal paste, and airflow.",
            })

    # Check Battery wear
    for b in (inventory.get("battery", {}).get("batteries") or []):
        wear = b.get("wear_percent")
        if wear is not None and wear >= 25:
            issues.append({
                "component": "Battery",
                "title": f"Battery wear at {wear}% (Health: {b.get('health_percent')}%)",
                "severity": "Medium" if wear < 45 else "High",
                "evidence": f"Design: {b.get('design_capacity_mwh')} mWh, Full Charge: {b.get('full_charge_capacity_mwh')} mWh, Cycles: {b.get('cycle_count')}",
                "recommendation": "Enable battery charge limit (80%) in Acer PredatorSense if plugged in most of the time; plan replacement if health drops below 60%.",
            })

    # Check Disk health status
    for d in disk_smart:
        hs = d.get("HealthStatus")
        if hs and hs != "Healthy":
            issues.append({
                "component": "Storage",
                "title": f"Disk {d.get('FriendlyName')} reports HealthStatus={hs}",
                "severity": "Critical",
                "evidence": json.dumps(d),
                "recommendation": "Back up critical data immediately and run vendor diagnostics.",
            })
        wear = d.get("Wear")
        if isinstance(wear, (int, float)) and wear >= 80:
            issues.append({
                "component": "Storage",
                "title": f"SSD {d.get('FriendlyName')} wear at {wear}%",
                "severity": "High",
                "evidence": f"StorageReliabilityCounter Wear={wear}%",
                "recommendation": "Monitor remaining endurance and maintain regular backups.",
            })

    if whea_events:
        issues.append({
            "component": "Hardware (WHEA)",
            "title": f"{len(whea_events)} WHEA hardware error(s) logged in last 30 days",
            "severity": "High",
            "evidence": whea_events[0].get("Message", "")[:250],
            "recommendation": "Investigate CPU/RAM/PCIe stability, BIOS updates, and temperatures.",
        })

    if inventory.get("problem_devices"):
        issues.append({
            "component": "Peripherals / Drivers",
            "title": f"{len(inventory['problem_devices'])} device(s) reporting PnP error status",
            "severity": "Medium",
            "evidence": ", ".join(str(d.get("Name")) for d in inventory["problem_devices"][:5]),
            "recommendation": "Inspect Device Manager for missing or malfunctioning drivers.",
        })

    return {
        "generated_at": now,
        "cpu_temperature_c": cpu_temp_c,
        "cpu_temp_status": "Verified" if cpu_temp_c is not None else "Unavailable (requires Admin)",
        "gpus_nvidia": inventory.get("gpus_nvidia", []),
        "disks_smart": disk_smart,
        "battery": inventory.get("battery", {}),
        "whea_errors_30d": len(whea_events),
        "whea_sample": whea_events[:10],
        "problem_devices": inventory.get("problem_devices", []),
        "issues": issues,
        "limitations": limitations,
    }


def collect_performance_multisample(samples: int = 3, interval_s: float = 2.0):
    now = datetime.now(timezone.utc).isoformat()
    snapshots = []

    # Prime cpu_percent
    psutil.cpu_percent(interval=0.2)
    disk_prev = psutil.disk_io_counters()
    net_prev = psutil.net_io_counters()
    t_prev = time.time()

    for i in range(samples):
        time.sleep(interval_s)
        t_now = time.time()
        dt = max(t_now - t_prev, 0.1)
        cpu_pct = psutil.cpu_percent(interval=None)
        cpu_per_core = psutil.cpu_percent(interval=None, percpu=True)
        vm = psutil.virtual_memory()
        sm = psutil.swap_memory()
        disk_now = psutil.disk_io_counters()
        net_now = psutil.net_io_counters()

        read_mb_s = round((disk_now.read_bytes - disk_prev.read_bytes) / (1024**2) / dt, 2) if disk_now and disk_prev else 0
        write_mb_s = round((disk_now.write_bytes - disk_prev.write_bytes) / (1024**2) / dt, 2) if disk_now and disk_prev else 0
        net_recv_mb_s = round((net_now.bytes_recv - net_prev.bytes_recv) / (1024**2) / dt, 3) if net_now and net_prev else 0
        net_sent_mb_s = round((net_now.bytes_sent - net_prev.bytes_sent) / (1024**2) / dt, 3) if net_now and net_prev else 0

        # GPU snapshot
        gpu_snap = None
        nv = run_cmd(["nvidia-smi", "--query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu", "--format=csv,noheader,nounits"])
        if not nv.startswith("ERROR:") and nv:
            parts = [p.strip() for p in nv.splitlines()[0].split(",")]
            if len(parts) >= 4:
                gpu_snap = {
                    "util_pct": float(parts[0]) if parts[0].replace(".", "").isdigit() else None,
                    "vram_used_mb": int(float(parts[1])) if parts[1].replace(".", "").isdigit() else None,
                    "vram_total_mb": int(float(parts[2])) if parts[2].replace(".", "").isdigit() else None,
                    "temp_c": float(parts[3]) if parts[3].replace(".", "").isdigit() else None,
                }

        snapshots.append({
            "sample": i + 1,
            "timestamp": datetime.now(timezone.utc).isoformat(),
            "cpu_percent": cpu_pct,
            "cpu_per_core_max": max(cpu_per_core) if cpu_per_core else 0,
            "ram_used_gb": round(vm.used / (1024**3), 2),
            "ram_available_gb": round(vm.available / (1024**3), 2),
            "ram_percent": vm.percent,
            "swap_used_gb": round(sm.used / (1024**3), 2),
            "swap_total_gb": round(sm.total / (1024**3), 2),
            "swap_percent": sm.percent,
            "disk_read_mb_s": read_mb_s,
            "disk_write_mb_s": write_mb_s,
            "net_recv_mb_s": net_recv_mb_s,
            "net_sent_mb_s": net_sent_mb_s,
            "gpu": gpu_snap,
        })
        disk_prev, net_prev, t_prev = disk_now, net_now, t_now

    # Top processes by RAM and CPU
    procs = []
    for p in psutil.process_iter(["pid", "name", "memory_info", "cpu_percent", "num_threads", "status"]):
        try:
            info = p.info
            rss_mb = round((info["memory_info"].rss if info["memory_info"] else 0) / (1024**2), 1)
            procs.append({
                "pid": info["pid"],
                "name": info["name"] or "unknown",
                "ram_mb": rss_mb,
                "cpu_percent": round(info["cpu_percent"] or 0.0, 1),
                "threads": info["num_threads"] or 0,
            })
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            continue

    # Aggregate by process name for cleaner view (e.g. Chrome/Edge/Code/Node)
    grouped = {}
    for pr in procs:
        nm = pr["name"]
        if nm not in grouped:
            grouped[nm] = {"name": nm, "instances": 0, "ram_mb": 0.0, "cpu_percent": 0.0, "threads": 0}
        grouped[nm]["instances"] += 1
        grouped[nm]["ram_mb"] = round(grouped[nm]["ram_mb"] + pr["ram_mb"], 1)
        grouped[nm]["cpu_percent"] = round(grouped[nm]["cpu_percent"] + pr["cpu_percent"], 1)
        grouped[nm]["threads"] += pr["threads"]

    top_ram_grouped = sorted(grouped.values(), key=lambda x: x["ram_mb"], reverse=True)[:20]
    top_ram_procs = sorted(procs, key=lambda x: x["ram_mb"], reverse=True)[:20]
    top_cpu_procs = sorted(procs, key=lambda x: x["cpu_percent"], reverse=True)[:15]

    # Pagefile & memory commit info via CIM
    ps_mem = r"""
$pf = @(Get-CimInstance Win32_PageFileUsage | Select-Object Name, AllocatedBaseSize, CurrentUsage, PeakUsage)
$os = Get-CimInstance Win32_OperatingSystem | Select-Object TotalVisibleMemorySize, FreePhysicalMemory, TotalVirtualMemorySize, FreeVirtualMemory
[PSCustomObject]@{ pagefiles=$pf; os_mem=$os } | ConvertTo-Json -Depth 4 -Compress
"""
    mem_extra = run_ps_json(ps_mem, timeout=15) or {}

    avg_cpu = round(sum(s["cpu_percent"] for s in snapshots) / len(snapshots), 1)
    avg_ram = round(sum(s["ram_percent"] for s in snapshots) / len(snapshots), 1)
    avg_swap = round(sum(s["swap_percent"] for s in snapshots) / len(snapshots), 1)

    bottlenecks = []
    if avg_ram >= 85:
        bottlenecks.append({
            "category": "RAM",
            "status": "Observed High Pressure",
            "detail": f"Average RAM utilization across {samples} samples is {avg_ram}% ({snapshots[-1]['ram_available_gb']} GB free).",
        })
    elif avg_ram >= 70:
        bottlenecks.append({
            "category": "RAM",
            "status": "Elevated Utilization",
            "detail": f"Average RAM utilization is {avg_ram}% — monitor heavy browsers/IDEs.",
        })
    if avg_cpu >= 80:
        bottlenecks.append({
            "category": "CPU",
            "status": "Observed High Load",
            "detail": f"Average CPU utilization across {samples} samples is {avg_cpu}%.",
        })
    if avg_swap >= 50:
        bottlenecks.append({
            "category": "Pagefile / Commit",
            "status": "Elevated Pagefile Use",
            "detail": f"Commit/swap usage is at {avg_swap}%.",
        })

    return {
        "generated_at": now,
        "sample_count": samples,
        "sample_interval_seconds": interval_s,
        "averages": {
            "cpu_percent": avg_cpu,
            "ram_percent": avg_ram,
            "swap_percent": avg_swap,
            "ram_total_gb": round(psutil.virtual_memory().total / (1024**3), 2),
            "ram_used_gb": snapshots[-1]["ram_used_gb"],
            "ram_available_gb": snapshots[-1]["ram_available_gb"],
        },
        "snapshots": snapshots,
        "pagefiles": mem_extra.get("pagefiles", []) if isinstance(mem_extra, dict) else [],
        "total_processes": len(procs),
        "top_ram_grouped": top_ram_grouped,
        "top_ram_processes": top_ram_procs,
        "top_cpu_processes": top_cpu_procs,
        "bottlenecks": bottlenecks,
    }


def main():
    print("[*] Collecting System Inventory...")
    inv = collect_system_inventory()
    (DATA_DIR / "system_inventory.json").write_text(json.dumps(inv, indent=2), encoding="utf-8")
    print(f"[OK] system_inventory.json written ({inv.get('computer', {}).get('Model', 'unknown')})")

    print("[*] Collecting Hardware Health Diagnostics...")
    hw = collect_hardware_health(inv)
    (DATA_DIR / "hardware_health.json").write_text(json.dumps(hw, indent=2), encoding="utf-8")
    print(f"[OK] hardware_health.json written ({len(hw['issues'])} issues, {len(hw['limitations'])} limitations)")

    print("[*] Collecting Multi-Sample Performance Metrics...")
    perf = collect_performance_multisample(samples=3, interval_s=2.0)
    (DATA_DIR / "performance.json").write_text(json.dumps(perf, indent=2), encoding="utf-8")
    print(f"[OK] performance.json written (Avg CPU: {perf['averages']['cpu_percent']}%, Avg RAM: {perf['averages']['ram_percent']}%)")


if __name__ == "__main__":
    main()

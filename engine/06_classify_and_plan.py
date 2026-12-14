"""ATLAS Audit Engine — Module 06: Data Validation, Intelligent Classification, Recovery Plan, SQLite DB & Reports"""
import json
import sqlite3
from datetime import datetime, timezone
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent.parent
DATA_DIR = BASE_DIR / "data"
SNAP_DIR = DATA_DIR / "snapshots"
REPORTS_DIR = BASE_DIR / "reports"
SNAP_DIR.mkdir(parents=True, exist_ok=True)
REPORTS_DIR.mkdir(parents=True, exist_ok=True)


def load_json(name: str) -> dict:
    p = DATA_DIR / name
    if p.exists():
        return json.loads(p.read_text(encoding="utf-8"))
    return {}


def build_classification_and_plan():
    now = datetime.now(timezone.utc).isoformat()
    sys_inv = load_json("system_inventory.json")
    hw = load_json("hardware_health.json")
    perf = load_json("performance.json")
    storage = load_json("storage.json")
    dups = load_json("duplicates.json")
    forgotten = load_json("forgotten_files.json")
    projects = load_json("projects.json")
    unnecessary = load_json("unnecessary_files.json")
    git_repos = load_json("git_repos.json")
    worktrees = load_json("worktrees.json")
    ai_ws = load_json("ai_workspaces.json")
    dev_deps = load_json("dev_dependencies.json")
    apps = load_json("applications.json")
    os_h = load_json("os_health.json")
    sec = load_json("security.json")
    tools = load_json("tools_registry.json")

    items = []  # Classified actionable items
    cleanup_actions = []  # Disjoint, non-double-counted cleanup plan actions
    item_id = 1

    def add_item(
        classification, title, category, severity, confidence,
        storage_gb, perf_impact, risk, action, evidence, deps, reversible, phase="Quick Wins"
    ):
        nonlocal item_id
        rec = {
            "id": f"ATL-{item_id:03d}",
            "classification": classification,
            "title": title,
            "category": category,
            "severity": severity,
            "confidence": confidence,
            "storage_impact_gb": round(storage_gb, 3),
            "performance_impact": perf_impact,
            "risk_level": risk,
            "recommended_action": action,
            "evidence": evidence,
            "dependencies": deps,
            "reversibility": reversible,
            "timeline": phase,
        }
        items.append(rec)
        item_id += 1
        return rec

    # 1. CRITICAL ISSUES: Drive C low space, Hardware, OS, Security
    for drv in storage.get("drives", []):
        if drv.get("drive") == "C:" and drv.get("used_percent", 0) >= 90:
            add_item(
                "Critical Issue",
                f"System drive C: is {drv['used_percent']}% full (only {drv['free_gb']} GB free)",
                "Storage",
                "Critical",
                "High",
                0.0,
                "High — Severe SSD write amplification, Windows Update failures, and pagefile throttling",
                "Low (cleanup)",
                "Free at least 80-120 GB on C: via low-risk cache/duplicate/temp cleanup and archiving.",
                f"C: used {drv['used_gb']} GB / {drv['total_gb']} GB ({drv['used_percent']}%)",
                "Windows OS, Pagefile, SSD wear leveling",
                "N/A",
                "Immediate Actions",
            )

    for iss in hw.get("issues", []):
        add_item(
            "Critical Issue" if iss["severity"] in ("Critical", "High") else "Review Required",
            iss["title"],
            "Hardware",
            iss["severity"],
            "High",
            0.0,
            "Medium-High",
            "Low",
            iss["recommendation"],
            iss["evidence"],
            iss["component"],
            "N/A",
            "Immediate Actions" if iss["severity"] in ("Critical", "High") else "This Week",
        )

    for iss in os_h.get("issues", []):
        add_item(
            "Critical Issue" if iss["severity"] in ("Critical", "High") else "Review Required",
            iss["title"],
            "Operating System",
            iss["severity"],
            "High",
            0.0,
            "Medium",
            iss.get("risk", "Low"),
            iss["recommendation"],
            f"{iss['frequency']} — {iss['evidence']}",
            "Windows OS / Drivers",
            "Reversible",
            "Immediate Actions" if iss["severity"] in ("Critical", "High") else "This Week",
        )

    for iss in sec.get("issues", []):
        add_item(
            "Critical Issue" if iss["severity"] in ("Critical", "High") else "Review Required",
            iss["title"],
            "Security",
            iss["severity"],
            "High",
            0.0,
            "None",
            "Low",
            iss["recommendation"],
            iss["evidence"],
            "System Security",
            "Reversible",
            "Immediate Actions" if iss["severity"] in ("Critical", "High") else "This Week",
        )

    # 2. PROTECTED ASSETS: Engineering/Creative Source Files & Dirty Git Repos
    pro_sum = projects.get("summary", {})
    if pro_sum.get("total_protected_files", 0) > 0:
        add_item(
            "Protected",
            f"{pro_sum['total_protected_files']:,} Professional Engineering, BIM, 3D & Creative Source Files",
            "Professional Assets",
            "Info",
            "High",
            pro_sum.get("total_protected_gb", 0.0),
            "None",
            "Critical if deleted",
            "Protect and maintain off-machine backups; never auto-delete regardless of age.",
            f"{pro_sum['total_asset_types']} recognized asset formats across local drives",
            "Original source designs & engineering models",
            "Irreversible if deleted",
            "Long-Term Maintenance",
        )

    dirty_repos = git_repos.get("summary", {}).get("dirty_repositories", 0)
    unpushed_repos = git_repos.get("summary", {}).get("unpushed_repositories", 0)
    if dirty_repos > 0 or unpushed_repos > 0:
        add_item(
            "Active",
            f"{dirty_repos} Git repos with uncommitted changes & {unpushed_repos} with unpushed commits",
            "Git Repositories",
            "Medium",
            "High",
            0.0,
            "None",
            "High if cleaned blindly",
            "Review, commit, and push active work before any workspace cleanup.",
            f"Discovered {git_repos.get('summary', {}).get('total_repositories', 0)} repositories total",
            "Active source code",
            "Irreversible if discarded",
            "This Week",
        )

    # 3. DISJOINT CLEANUP OPPORTUNITIES (No Double-Counting!)
    # We track disjoint categories explicitly:
    # A) Temp files & Crash dumps
    # B) Recycle Bin
    # C) Reproducible Dev Package Caches (npm, pnpm, pip, uv, cargo, bun, nuget)
    # D) Verified Exact Duplicate Files (excluding temp/recycle/caches)
    # E) Obsolete Installers & Incomplete Downloads in Downloads
    # F) Reproducible node_modules / Rust target / __pycache__ in inactive/old dirs (moderate risk)
    # G) Completed / Merged Git Worktrees
    # H) Project Render/Autosave Caches (Intermediate, DerivedDataCache, Media Cache)

    special_map = {b["bucket"]: b for b in storage.get("special_buckets", [])}
    unnec_cats = unnecessary.get("categories", {})

    def add_cleanup(
        title, bucket_type, risk_tier, timeline, gb, confidence,
        what_changes, why, perf_benefit, risks, reversible, evidence, count_label=""
    ):
        if gb <= 0.005:
            return
        act = {
            "id": f"CLN-{len(cleanup_actions)+1:03d}",
            "title": title,
            "category": bucket_type,
            "risk_tier": risk_tier,  # Low-Risk | Moderate-Risk | Archive
            "timeline": timeline,
            "recoverable_gb": round(gb, 3),
            "confidence": confidence,
            "what_changes": what_changes,
            "why_recommended": why,
            "performance_benefit": perf_benefit,
            "risks": risks,
            "reversibility": reversible,
            "evidence": evidence,
            "item_count": count_label,
            "approval_required": True,
        }
        cleanup_actions.append(act)
        add_item(
            "Safe Cleanup Candidate" if risk_tier == "Low-Risk" else ("Archive Recommended" if risk_tier == "Archive" else "Review Required"),
            title,
            bucket_type,
            "Medium" if gb >= 5 else "Low",
            confidence,
            gb,
            perf_benefit,
            risk_tier,
            what_changes,
            evidence,
            "None (disjoint bucket)",
            reversible,
            timeline,
        )

    # A) Temp + Crash Dumps
    temp_gb = unnec_cats.get("temp_files", {}).get("gb", 0)
    dump_gb = unnec_cats.get("crash_dumps", {}).get("gb", 0)
    if temp_gb + dump_gb > 0.01:
        add_cleanup(
            "Clear User Temp Files & Old Crash Dumps",
            "Cache & Temp Cleanup",
            "Low-Risk",
            "Quick Wins",
            temp_gb + dump_gb,
            "High",
            "Removes files in AppData\\Local\\Temp and old .dmp/.mdmp crash dumps.",
            "Temporary files and old dumps are safe to purge after inspection.",
            "Frees system drive C: space immediately",
            "Very low (skip any currently locked files)",
            "Not reversible (reproducible/transient data)",
            f"Temp: {temp_gb} GB ({unnec_cats.get('temp_files', {}).get('count', 0):,} files), Dumps: {dump_gb} GB",
            f"{unnec_cats.get('temp_files', {}).get('count', 0) + unnec_cats.get('crash_dumps', {}).get('count', 0):,} files",
        )

    # B) Recycle Bin
    rb = special_map.get("Recycle Bin", {})
    if rb.get("gb", 0) > 0.01:
        add_cleanup(
            "Empty Windows Recycle Bin",
            "Cache & Temp Cleanup",
            "Low-Risk",
            "Quick Wins",
            rb["gb"],
            "High",
            "Permanently clears already-deleted items sitting in $Recycle.Bin.",
            "Items were previously sent to Recycle Bin by the user.",
            "Immediate free space recovery",
            "Low — verify nothing needed is inside before emptying",
            "Not reversible once emptied",
            f"{rb['count']:,} items consuming {rb['gb']} GB",
            f"{rb['count']:,} items",
        )

    # C) Reproducible Package Manager Caches (excluding AI models so user chooses separately)
    pkg_caches = [c for c in dev_deps.get("package_and_model_caches", []) if "AI Models" not in c.get("reproducibility", "")]
    pkg_cache_gb = sum(c["size_gb"] for c in pkg_caches)
    if pkg_cache_gb > 0.05:
        add_cleanup(
            "Prune Reproducible Package Manager Caches (npm/pnpm/pip/uv/cargo/bun/nuget)",
            "Dev Environment Cleanup",
            "Low-Risk",
            "Quick Wins",
            pkg_cache_gb,
            "High",
            "Clears local package download caches via native package manager commands.",
            "100% reproducible from public registries on next install.",
            "Significant C: drive relief",
            "Very low (slower next offline install)",
            "Fully reproducible via package managers",
            ", ".join(f"{c['name']}: {c['size_gb']} GB" for c in pkg_caches[:6]),
            f"{len(pkg_caches)} caches",
        )

    # C2) AI Model Caches (Moderate-Risk because large re-downloads)
    ai_caches = [c for c in dev_deps.get("package_and_model_caches", []) if "AI Models" in c.get("reproducibility", "")]
    ai_cache_gb = sum(c["size_gb"] for c in ai_caches)
    if ai_cache_gb > 0.1:
        add_cleanup(
            "Review & Prune Unused Local AI Model Caches (HuggingFace / Ollama)",
            "Dev Environment Cleanup",
            "Moderate-Risk",
            "This Week",
            ai_cache_gb,
            "Medium",
            "Removes unused local LLM/diffusion weights while keeping active models.",
            "AI weights are reproducible but large to re-download.",
            "Major storage relief on primary drive",
            "Medium — requires re-downloading if needed again",
            "Re-downloadable from HuggingFace/Ollama",
            ", ".join(f"{c['name']}: {c['size_gb']} GB" for c in ai_caches),
            f"{len(ai_caches)} model stores",
        )

    # D) Verified Exact Duplicate Files
    dup_gb = dups.get("summary", {}).get("total_recoverable_gb", 0)
    dup_cnt = dups.get("summary", {}).get("verified_redundant_files", 0)
    if dup_gb > 0.05:
        add_cleanup(
            "Remove Verified Exact Duplicate Files (SHA-256 Confirmed)",
            "Duplicate Removal",
            "Low-Risk",
            "Quick Wins",
            dup_gb,
            "High",
            "Moves redundant byte-identical copies to Recycle Bin while keeping the primary recommended copy.",
            "Every group is verified via full SHA-256 content hash.",
            "Direct disk space recovery with zero data loss",
            "Low when using Recycle Bin / quarantine",
            "Reversible via Recycle Bin",
            f"{dups.get('summary', {}).get('verified_groups_count', 0)} verified groups, {dup_cnt} redundant files",
            f"{dup_cnt} files",
        )

    # E) Obsolete Installers & Incomplete Downloads
    inst_gb = unnec_cats.get("obsolete_installers", {}).get("gb", 0)
    inc_gb = unnec_cats.get("incomplete_downloads", {}).get("gb", 0)
    if inst_gb + inc_gb > 0.05:
        add_cleanup(
            "Remove Obsolete Installers (>30d) & Incomplete Downloads",
            "Cache & Temp Cleanup",
            "Low-Risk",
            "Quick Wins",
            inst_gb + inc_gb,
            "High",
            "Moves old .exe/.msi installers in Downloads and .crdownload/.part files to Recycle Bin.",
            "Installers are rarely needed once software is installed; partial downloads are broken.",
            "Cleans Downloads and frees C: drive space",
            "Very low",
            "Reversible via Recycle Bin",
            f"Installers: {inst_gb} GB ({unnec_cats.get('obsolete_installers', {}).get('count', 0)} files), Partial: {inc_gb} GB",
            f"{unnec_cats.get('obsolete_installers', {}).get('count', 0) + unnec_cats.get('incomplete_downloads', {}).get('count', 0)} files",
        )

    # F) Shader & Application Caches
    sh_gb = special_map.get("Shader Caches", {}).get("gb", 0)
    appc_gb = special_map.get("Application Caches", {}).get("gb", 0)
    if sh_gb + appc_gb > 0.2:
        add_cleanup(
            "Trim Application & GPU Shader Caches",
            "Cache & Temp Cleanup",
            "Low-Risk",
            "This Week",
            sh_gb + appc_gb,
            "Medium",
            "Clears browser/app AppData caches and stale GPU shader caches.",
            "Apps and GPU drivers regenerate needed cache files automatically.",
            "Recovers C: drive space",
            "Low (brief shader recompile on next game/app launch)",
            "Auto-regenerated by apps",
            f"App caches: {appc_gb} GB, Shader caches: {sh_gb} GB",
            "AppData caches",
        )

    # G) Old Archives in Downloads (Archive Recommended)
    arch_gb = unnec_cats.get("old_archives_downloads", {}).get("gb", 0)
    if arch_gb > 0.1:
        add_cleanup(
            "Archive or Remove Old Compressed Archives (>90d) in Downloads",
            "Archiving",
            "Archive",
            "This Week",
            arch_gb,
            "Medium",
            "Move large old .zip/.rar/.7z/.iso files from C:\\Downloads to E: archive or remove if already extracted.",
            "Downloads often accumulates extracted archives that stay indefinitely.",
            "Frees C: drive space while preserving data on E:",
            "Low when moved to archive",
            "Fully reversible",
            f"{unnec_cats.get('old_archives_downloads', {}).get('count', 0)} archives totaling {arch_gb} GB",
            f"{unnec_cats.get('old_archives_downloads', {}).get('count', 0)} files",
        )

    # H) Project Render / Build / DerivedDataCache (Moderate-Risk)
    pcache_gb = projects.get("summary", {}).get("project_cache_gb", 0)
    if pcache_gb > 0.2:
        add_cleanup(
            "Clean Reproducible Project Caches (Intermediate / DerivedDataCache / Media Cache)",
            "Dev Environment Cleanup",
            "Moderate-Risk",
            "This Week",
            pcache_gb,
            "Medium",
            "Removes generated build/render caches for inactive creative/Unreal projects while keeping all source files intact.",
            "Generated caches can be rebuilt from source projects.",
            "Recovers substantial space without touching source assets",
            "Medium — next project open will rebuild shaders/caches",
            "Reproducible from project source",
            f"{projects.get('summary', {}).get('project_cache_dirs_count', 0)} cache directories totaling {pcache_gb} GB",
            f"{projects.get('summary', {}).get('project_cache_dirs_count', 0)} dirs",
        )

    # I) Completed / Inactive Git Worktrees
    wt_sum = worktrees.get("summary", {})
    if wt_sum.get("inactive_or_completed_worktrees", 0) > 0:
        wt_gb = round(
            sum(w.get("size_mb", 0) for w in worktrees.get("worktrees", [])
                if not w.get("is_primary") and w.get("status") in ("Completed (Merged)", "Inactive / Abandoned", "Missing / Orphaned")) / 1024.0,
            3,
        )
        add_cleanup(
            f"Clean Up {wt_sum['inactive_or_completed_worktrees']} Inactive/Merged Git Worktree(s)",
            "Git Worktree Cleanup",
            "Moderate-Risk",
            "This Week",
            max(wt_gb, 0.01),
            "High",
            "Runs `git worktree remove` only on verified merged/clean worktrees after approval.",
            "Eliminates redundant working trees and stale worktree metadata.",
            "Reduces dev clutter and frees disk space",
            "Low for merged clean worktrees; verify unique commits first",
            "Branches remain in Git history if merged",
            f"{wt_sum['inactive_or_completed_worktrees']} inactive/completed secondary worktrees",
            f"{wt_sum['inactive_or_completed_worktrees']} worktrees",
        )

    # Total recoverable breakdown (disjoint!)
    low_risk_gb = round(sum(a["recoverable_gb"] for a in cleanup_actions if a["risk_tier"] == "Low-Risk"), 2)
    mod_risk_gb = round(sum(a["recoverable_gb"] for a in cleanup_actions if a["risk_tier"] == "Moderate-Risk"), 2)
    archive_gb = round(sum(a["recoverable_gb"] for a in cleanup_actions if a["risk_tier"] == "Archive"), 2)
    total_rec_gb = round(low_risk_gb + mod_risk_gb + archive_gb, 2)

    # === TRANSPARENT HEALTH SCORES (with explicit calculation method & missing data notes) ===
    c_drive = next((d for d in storage.get("drives", []) if d.get("drive") == "C:"), {})
    c_used = c_drive.get("used_percent", 50)
    storage_score = max(15, min(100, int(100 - max(0, c_used - 65) * 2.2)))

    hw_issues = len(hw.get("issues", []))
    hw_missing = len(hw.get("limitations", []))
    hardware_score = max(40, 100 - hw_issues * 15 - (5 if hw_missing > 0 else 0))

    os_issues = len(os_h.get("issues", []))
    os_score = max(30, 100 - os_issues * 12)

    sec_issues = len(sec.get("issues", []))
    sec_missing = len(sec.get("limitations", []))
    security_score = max(35, 100 - sec_issues * 15 - (5 if sec_missing > 0 else 0))

    avg_ram = perf.get("averages", {}).get("ram_percent", 50)
    perf_score = max(30, min(100, int(100 - max(0, avg_ram - 65) * 1.4)))

    git_s = git_repos.get("summary", {})
    dev_penalties = min(40, git_s.get("dirty_repositories", 0) * 2 + git_s.get("total_stale_branches", 0) + wt_sum.get("inactive_or_completed_worktrees", 0) * 3)
    dev_score = max(40, 100 - dev_penalties)

    overall_score = int(round(
        storage_score * 0.25 + hardware_score * 0.15 + os_score * 0.15 +
        security_score * 0.20 + perf_score * 0.15 + dev_score * 0.10
    ))

    health_scores = {
        "overall": overall_score,
        "storage": storage_score,
        "hardware": hardware_score,
        "os_software": os_score,
        "security": security_score,
        "performance": perf_score,
        "dev_environment": dev_score,
        "methodology": (
            "Weighted average: Storage (25%, penalized when C: >65% full), Security (20%, -15 per confirmed issue, -5 if unverified checks), "
            "Hardware (15%, -15 per issue, -5 for non-admin sensor limits), OS/Software (15%, -12 per confirmed issue), "
            "Performance (15%, penalized when multi-sample RAM >65%), Dev Environment (10%, penalized for dirty repos, stale branches, inactive worktrees)."
        ),
        "missing_data_notes": (
            hw.get("limitations", []) + os_h.get("limitations", []) + sec.get("limitations", [])
        ),
    }

    # Build master summary
    abandoned_scratch = sum(1 for p in ai_ws.get("scratch_projects", []) if p.get("status") == "Abandoned Candidate")
    abandoned_total = git_s.get("inactive_repos_count", 0) + abandoned_scratch

    summary = {
        "generated_at": now,
        "machine_name": sys_inv.get("hostname", "Unknown"),
        "machine_model": f"{sys_inv.get('computer', {}).get('Manufacturer', '')} {sys_inv.get('computer', {}).get('Model', '')}".strip(),
        "os_caption": sys_inv.get("os", {}).get("Caption", "Windows"),
        "health_scores": health_scores,
        "kpis": {
            "drives_scanned": storage.get("summary", {}).get("drives_scanned", 0),
            "files_inspected": storage.get("summary", {}).get("total_files_inspected", 0),
            "total_capacity_gb": storage.get("summary", {}).get("total_capacity_gb", 0),
            "total_used_gb": storage.get("summary", {}).get("total_used_gb", 0),
            "total_free_gb": storage.get("summary", {}).get("total_free_gb", 0),
            "estimated_recoverable_gb": total_rec_gb,
            "low_risk_recoverable_gb": low_risk_gb,
            "moderate_risk_recoverable_gb": mod_risk_gb,
            "archive_recoverable_gb": archive_gb,
            "verified_duplicate_files": dups.get("summary", {}).get("verified_redundant_files", 0),
            "verified_duplicate_groups": dups.get("summary", {}).get("verified_groups_count", 0),
            "git_repos_total": git_s.get("total_repositories", 0),
            "inactive_worktrees": wt_sum.get("inactive_or_completed_worktrees", 0),
            "stale_branches": git_s.get("total_stale_branches", 0),
            "abandoned_projects": abandoned_total,
            "protected_pro_files": pro_sum.get("total_protected_files", 0),
            "system_issues": len(os_h.get("issues", [])),
            "hardware_issues": len(hw.get("issues", [])),
            "security_issues": len(sec.get("issues", [])),
            "critical_issues_total": sum(1 for i in items if i["classification"] == "Critical Issue"),
            "installed_apps": apps.get("summary", {}).get("total_installed_apps", 0),
            "winget_updates": apps.get("summary", {}).get("updates_available_count", 0),
            "avg_cpu_percent": perf.get("averages", {}).get("cpu_percent", 0),
            "avg_ram_percent": perf.get("averages", {}).get("ram_percent", 0),
        },
        "audit_coverage": {
            "drives_accessible": storage.get("summary", {}).get("drives_scanned", 0),
            "inaccessible_dirs": storage.get("summary", {}).get("inaccessible_dirs_count", 0),
            "cloud_only_skipped": storage.get("summary", {}).get("cloud_only_files_skipped", 0),
            "admin_elevated": False,
            "limitations_count": len(health_scores["missing_data_notes"]),
        },
    }

    (DATA_DIR / "classification.json").write_text(json.dumps({"generated_at": now, "items": items}, indent=2), encoding="utf-8")
    (DATA_DIR / "cleanup_plan.json").write_text(json.dumps({
        "generated_at": now,
        "totals": {
            "total_recoverable_gb": total_rec_gb,
            "low_risk_gb": low_risk_gb,
            "moderate_risk_gb": mod_risk_gb,
            "archive_gb": archive_gb,
        },
        "actions": cleanup_actions,
    }, indent=2), encoding="utf-8")
    (DATA_DIR / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")

    # Save Snapshot & Update Audit History
    snap_id = datetime.now(timezone.utc).strftime("%Y%m%d_%H%M%S")
    snap_path = SNAP_DIR / f"snapshot_{snap_id}.json"
    snap_payload = {"snapshot_id": snap_id, "timestamp": now, "health_scores": health_scores, "kpis": summary["kpis"]}
    snap_path.write_text(json.dumps(snap_payload, indent=2), encoding="utf-8")

    history = []
    for sp in sorted(SNAP_DIR.glob("snapshot_*.json"), reverse=True)[:30]:
        try:
            history.append(json.loads(sp.read_text(encoding="utf-8")))
        except Exception:
            pass
    (DATA_DIR / "audit_history.json").write_text(json.dumps({"snapshots": history}, indent=2), encoding="utf-8")

    # Persist into SQLite local database (atlas.db)
    db_path = DATA_DIR / "atlas.db"
    conn = sqlite3.connect(db_path)
    cur = conn.cursor()
    cur.execute("CREATE TABLE IF NOT EXISTS snapshots (id TEXT PRIMARY KEY, timestamp TEXT, overall_score INTEGER, summary_json TEXT)")
    cur.execute("CREATE TABLE IF NOT EXISTS datasets (name TEXT PRIMARY KEY, updated_at TEXT, payload_json TEXT)")
    cur.execute("INSERT OR REPLACE INTO snapshots VALUES (?, ?, ?, ?)", (snap_id, now, overall_score, json.dumps(snap_payload)))
    for fn in [
        "summary.json", "system_inventory.json", "hardware_health.json", "performance.json",
        "storage.json", "duplicates.json", "forgotten_files.json", "projects.json",
        "unnecessary_files.json", "git_repos.json", "worktrees.json", "ai_workspaces.json",
        "dev_dependencies.json", "applications.json", "os_health.json", "security.json",
        "classification.json", "cleanup_plan.json", "tools_registry.json", "audit_history.json"
    ]:
        fp = DATA_DIR / fn
        if fp.exists():
            cur.execute("INSERT OR REPLACE INTO datasets VALUES (?, ?, ?)", (fn.replace(".json", ""), now, fp.read_text(encoding="utf-8")))
    conn.commit()
    conn.close()

    # Generate Executive Markdown Report in reports/
    k = summary["kpis"]
    report_md = f"""# ATLAS — Executive Personal Computer Audit Report

**Generated:** {now}  
**Machine:** {summary['machine_name']} ({summary['machine_model']})  
**OS:** {summary['os_caption']}  
**Overall Health Score:** **{overall_score} / 100**

## Key Metrics
| Metric | Value |
|---|---|
| Drives Scanned | {k['drives_scanned']} |
| Files Inspected | {k['files_inspected']:,} |
| Storage Used / Capacity | {k['total_used_gb']} GB / {k['total_capacity_gb']} GB ({k['total_free_gb']} GB free) |
| Estimated Recoverable Storage (Disjoint) | **{k['estimated_recoverable_gb']} GB** (Low-risk: {k['low_risk_recoverable_gb']} GB, Moderate: {k['moderate_risk_recoverable_gb']} GB, Archive: {k['archive_recoverable_gb']} GB) |
| Verified Duplicate Files (SHA-256) | {k['verified_duplicate_files']:,} redundant files across {k['verified_duplicate_groups']} groups |
| Git Repositories / Stale Branches | {k['git_repos_total']} repos / {k['stale_branches']} stale branches |
| Inactive/Completed Git Worktrees | {k['inactive_worktrees']} |
| Abandoned Project Candidates | {k['abandoned_projects']} |
| Protected Engineering/Creative Assets | {k['protected_pro_files']:,} files |
| Confirmed Issues (System / Hardware / Security) | {k['system_issues']} / {k['hardware_issues']} / {k['security_issues']} |
| Multi-Sample Avg CPU / RAM | {k['avg_cpu_percent']}% CPU / {k['avg_ram_percent']}% RAM |

## Prioritized Recovery & Optimization Plan (Approval Required)
"""
    for act in cleanup_actions:
        report_md += f"- **[{act['risk_tier']} | {act['timeline']}] {act['title']}** — Est. **{act['recoverable_gb']} GB** ({act['evidence']})\n"

    report_md += "\n## Audit Limitations & Unverified Areas\n"
    for lim in health_scores["missing_data_notes"]:
        report_md += f"- {lim}\n"

    (REPORTS_DIR / "EXECUTIVE_AUDIT_REPORT.md").write_text(report_md, encoding="utf-8")
    print(f"[OK] Classification, Cleanup Plan ({total_rec_gb} GB recoverable), atlas.db & Executive Report written!")


if __name__ == "__main__":
    build_classification_and_plan()

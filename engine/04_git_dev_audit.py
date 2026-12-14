"""ATLAS Audit Engine — Module 04: Git Repositories, Worktrees, Scratch/AI Workspaces & Dev Dependencies"""
import json
import os
import re
import subprocess
import time
from collections import defaultdict
from datetime import datetime, timezone
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent.parent
DATA_DIR = BASE_DIR / "data"
DATA_DIR.mkdir(parents=True, exist_ok=True)

CRED_RE = re.compile(r"(https?://)([^/@\s]+)@")
SKIP_DIRS = {
    "windows", "program files", "program files (x86)", "programdata",
    "$recycle.bin", "system volume information", "node_modules", ".venv", "venv",
    "__pycache__", "target", "dist", "build", ".next", ".nuxt", "site-packages",
    "appdata", "packages", "cache", "caches",
}


def redact_url(url: str) -> str:
    return CRED_RE.sub(r"\1<redacted>@", url.strip())


def run_git(repo_path: str, args: list[str], timeout: int = 12) -> tuple[int, str]:
    try:
        p = subprocess.run(
            ["git", "-C", repo_path] + args,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
        )
        return p.returncode, p.stdout.strip()
    except Exception as e:
        return -1, str(e)


def dir_size_bytes(path: str, max_files: int = 50000) -> int:
    total = 0
    count = 0
    stack = [path]
    while stack:
        curr = stack.pop()
        try:
            with os.scandir(curr) as it:
                for e in it:
                    try:
                        st = e.stat(follow_symlinks=False)
                        if getattr(st, "st_file_attributes", 0) & 0x400:
                            continue
                        if e.is_dir(follow_symlinks=False):
                            stack.append(e.path)
                        else:
                            total += st.st_size
                            count += 1
                            if count >= max_files:
                                return total
                    except OSError:
                        continue
        except OSError:
            continue
    return total


def find_git_repos() -> list[tuple[str, bool]]:
    """Returns list of (repo_root, is_worktree_file)."""
    roots_to_scan = [
        os.path.expanduser("~"),
        "E:\\",
        "D:\\",
        "F:\\",
    ]
    found = []
    seen = set()

    for root in roots_to_scan:
        if not os.path.exists(root):
            continue
        stack = [(root, 0)]
        while stack:
            curr, depth = stack.pop()
            if depth > 7:
                continue
            try:
                with os.scandir(curr) as it:
                    entries = list(it)
            except OSError:
                continue

            git_entry = None
            subdirs = []
            for e in entries:
                nl = e.name.lower()
                if nl == ".git":
                    git_entry = e
                elif e.is_dir(follow_symlinks=False):
                    try:
                        if getattr(e.stat(follow_symlinks=False), "st_file_attributes", 0) & 0x400:
                            continue
                    except OSError:
                        continue
                    if nl not in SKIP_DIRS or (curr.lower() == os.path.expanduser("~").lower() and nl in (".gemini", ".agents", ".claude", ".codex")):
                        subdirs.append(e.path)

            if git_entry is not None:
                norm = os.path.normcase(os.path.abspath(curr))
                if norm not in seen:
                    seen.add(norm)
                    is_wt_file = git_entry.is_file(follow_symlinks=False)
                    found.append((curr, is_wt_file))
                # Still check subdirs for nested worktrees/submodules only if depth <= 4
                if depth <= 4:
                    for sd in subdirs:
                        if os.path.basename(sd).lower() in ("worktrees", ".worktrees", "projects", "repos", "scratch"):
                            stack.append((sd, depth + 1))
                continue

            for sd in subdirs:
                stack.append((sd, depth + 1))

    return found


def inspect_repo(repo_path: str) -> tuple[dict, list[dict]]:
    now_ts = time.time()
    name = os.path.basename(repo_path) or repo_path

    # Remotes (redacted)
    _, rem_out = run_git(repo_path, ["remote", "-v"])
    remotes = {}
    for line in rem_out.splitlines():
        parts = line.split()
        if len(parts) >= 2:
            remotes[parts[0]] = redact_url(parts[1])

    # Current branch & detached HEAD
    rc_b, branch = run_git(repo_path, ["rev-parse", "--abbrev-ref", "HEAD"])
    detached = (branch == "HEAD")
    if rc_b != 0:
        branch = "unborn/empty"

    # Last commit
    _, log_out = run_git(repo_path, ["log", "-1", "--format=%ct|%cI|%s"])
    last_commit_ts = 0
    last_commit_iso = None
    last_commit_msg = ""
    if "|" in log_out:
        p = log_out.split("|", 2)
        if p[0].isdigit():
            last_commit_ts = int(p[0])
        last_commit_iso = p[1]
        last_commit_msg = p[2][:120]
    days_since_commit = int((now_ts - last_commit_ts) / 86400) if last_commit_ts else None

    # Working tree status
    _, st_out = run_git(repo_path, ["status", "--porcelain"])
    uncommitted = 0
    untracked = 0
    for line in st_out.splitlines():
        if line.startswith("??"):
            untracked += 1
        elif line.strip():
            uncommitted += 1

    # Branches detail
    _, br_out = run_git(repo_path, ["for-each-ref", "--format=%(refname:short)|%(upstream:short)|%(upstream:track)|%(committerdate:unix)", "refs/heads"])
    local_branches = []
    stale_branches = []
    gone_upstream_branches = []
    unpushed_commits_total = 0

    for line in br_out.splitlines():
        parts = line.split("|")
        if len(parts) < 4:
            continue
        bname, upstream, track, bts = parts[0], parts[1], parts[2], int(parts[3]) if parts[3].isdigit() else 0
        age_d = int((now_ts - bts) / 86400) if bts else None
        ahead = 0
        behind = 0
        m_a = re.search(r"ahead (\d+)", track)
        m_b = re.search(r"behind (\d+)", track)
        if m_a:
            ahead = int(m_a.group(1))
            unpushed_commits_total += ahead
        if m_b:
            behind = int(m_b.group(1))
        is_gone = "gone" in track.lower()
        is_stale = (age_d is not None and age_d >= 90 and bname not in ("main", "master", "develop", "dev"))
        binfo = {
            "name": bname,
            "upstream": upstream or None,
            "ahead": ahead,
            "behind": behind,
            "upstream_gone": is_gone,
            "age_days": age_d,
            "is_stale": is_stale,
        }
        local_branches.append(binfo)
        if is_stale:
            stale_branches.append(bname)
        if is_gone:
            gone_upstream_branches.append(bname)

    # Merged branches into HEAD (read-only)
    _, merged_out = run_git(repo_path, ["branch", "--merged"])
    merged_branches = [b.strip().lstrip("*+ ") for b in merged_out.splitlines() if b.strip() and b.strip().lstrip("*+ ") not in (branch, "main", "master")]

    # Stashes, tags, submodules, git objects
    _, stash_out = run_git(repo_path, ["stash", "list"])
    stash_count = len([l for l in stash_out.splitlines() if l.strip()])
    _, tag_out = run_git(repo_path, ["tag"])
    tag_count = len([l for l in tag_out.splitlines() if l.strip()])
    _, sub_out = run_git(repo_path, ["submodule", "status"])
    submodules = [l.strip() for l in sub_out.splitlines() if l.strip()]

    git_dir = os.path.join(repo_path, ".git")
    git_dir_mb = round(dir_size_bytes(git_dir, max_files=20000) / (1024**2), 2) if os.path.isdir(git_dir) else 0
    total_mb = round(dir_size_bytes(repo_path, max_files=35000) / (1024**2), 2)
    has_lfs = os.path.exists(os.path.join(git_dir, "lfs")) if os.path.isdir(git_dir) else False

    # Worktrees (dedicated)
    _, wt_out = run_git(repo_path, ["worktree", "list", "--porcelain"])
    worktrees = []
    if wt_out:
        blocks = wt_out.split("\n\n")
        for idx, blk in enumerate(blocks):
            if not blk.strip():
                continue
            wt = {
                "repo_name": name,
                "repo_root": repo_path,
                "is_primary": idx == 0,
                "path": "",
                "head": "",
                "branch": None,
                "detached": False,
                "locked": False,
                "prunable": False,
                "exists": True,
                "dirty_changes": 0,
                "untracked_files": 0,
                "unpushed_commits": 0,
                "size_mb": 0,
                "status": "Active",
                "recommendation": "Retain (Primary worktree)",
            }
            for ln in blk.splitlines():
                if ln.startswith("worktree "):
                    wt["path"] = ln[9:].strip()
                elif ln.startswith("HEAD "):
                    wt["head"] = ln[5:].strip()[:10]
                elif ln.startswith("branch "):
                    wt["branch"] = ln[7:].replace("refs/heads/", "").strip()
                elif ln.strip() == "detached":
                    wt["detached"] = True
                elif ln.startswith("locked"):
                    wt["locked"] = True
                elif ln.startswith("prunable"):
                    wt["prunable"] = True

            if not wt["path"]:
                continue
            wt["exists"] = os.path.exists(wt["path"])
            if not wt["is_primary"]:
                if not wt["exists"] or wt["prunable"]:
                    wt["status"] = "Missing / Orphaned"
                    wt["recommendation"] = "Candidate for metadata prune (requires approval)"
                else:
                    wt["size_mb"] = round(dir_size_bytes(wt["path"], max_files=15000) / (1024**2), 2)
                    _, wst = run_git(wt["path"], ["status", "--porcelain"])
                    for sl in wst.splitlines():
                        if sl.startswith("??"):
                            wt["untracked_files"] += 1
                        elif sl.strip():
                            wt["dirty_changes"] += 1
                    _, wlog = run_git(wt["path"], ["log", "-1", "--format=%ct"])
                    wt_age = int((now_ts - int(wlog)) / 86400) if wlog.isdigit() else None
                    wt["age_days"] = wt_age
                    is_merged = wt["branch"] in merged_branches if wt["branch"] else False
                    wt["is_merged"] = is_merged
                    if wt["dirty_changes"] > 0 or wt["untracked_files"] > 0:
                        wt["status"] = "Dirty (Uncommitted Work)"
                        wt["recommendation"] = "PROTECT — Contains uncommitted/untracked changes; inspect before touching"
                    elif wt["locked"]:
                        wt["status"] = "Locked"
                        wt["recommendation"] = "Investigate — Worktree is explicitly locked"
                    elif is_merged:
                        wt["status"] = "Completed (Merged)"
                        wt["recommendation"] = "Safe removal candidate (branch already merged, clean working tree) — requires approval"
                    elif wt_age is not None and wt_age >= 60:
                        wt["status"] = "Inactive / Abandoned"
                        wt["recommendation"] = "Review required — Inactive >60 days; verify no unique unpushed commits before removal"
                    else:
                        wt["status"] = "Active"
                        wt["recommendation"] = "Retain — Active secondary worktree"
            else:
                wt["size_mb"] = total_mb
                wt["dirty_changes"] = uncommitted
                wt["untracked_files"] = untracked
            worktrees.append(wt)

    # Activity classification
    if uncommitted > 0 or untracked > 0 or unpushed_commits_total > 0:
        activity = "Active (Uncommitted/Unpushed Work)"
    elif days_since_commit is not None and days_since_commit <= 30:
        activity = "Active"
    elif days_since_commit is not None and days_since_commit <= 180:
        activity = "Moderate"
    elif days_since_commit is not None and days_since_commit > 180:
        activity = "Inactive / Archive Candidate"
    else:
        activity = "Empty / Unknown"

    repo_info = {
        "name": name,
        "path": repo_path,
        "total_mb": total_mb,
        "git_dir_mb": git_dir_mb,
        "remotes": remotes,
        "primary_remote": next(iter(remotes.values()), None),
        "current_branch": branch,
        "detached_head": detached,
        "last_commit_date": last_commit_iso,
        "last_commit_message": last_commit_msg,
        "days_since_commit": days_since_commit,
        "uncommitted_changes": uncommitted,
        "untracked_files": untracked,
        "unpushed_commits": unpushed_commits_total,
        "local_branches_count": len(local_branches),
        "local_branches": local_branches[:30],
        "merged_branches_count": len(merged_branches),
        "merged_branches": merged_branches[:20],
        "stale_branches_count": len(stale_branches),
        "stale_branches": stale_branches[:20],
        "gone_upstream_count": len(gone_upstream_branches),
        "stash_count": stash_count,
        "tag_count": tag_count,
        "submodules_count": len(submodules),
        "has_lfs": has_lfs,
        "worktrees_count": len(worktrees),
        "activity_status": activity,
    }
    return repo_info, worktrees


def inspect_ai_workspaces():
    home = os.path.expanduser("~")
    targets = [
        ("Antigravity Scratch Projects", os.path.join(home, ".gemini", "antigravity", "scratch"), "Scratch / Prototypes"),
        ("Antigravity Brain & Artifacts", os.path.join(home, ".gemini", "antigravity", "brain"), "AI Sessions & Artifacts"),
        ("Gemini Config & Skills", os.path.join(home, ".gemini"), "Gemini / Antigravity Root"),
        ("Shared Agent Skills", os.path.join(home, ".agents"), "AI Agent Skills"),
        ("Claude Code Home", os.path.join(home, ".claude"), "Claude Code"),
        ("Codex Home", os.path.join(home, ".codex"), "OpenAI Codex"),
        ("Cursor Config", os.path.join(home, ".cursor"), "Cursor IDE"),
        ("VS Code Extensions & Config", os.path.join(home, ".vscode"), "VS Code"),
        ("VS Code AppData Cache", os.path.join(home, "AppData", "Roaming", "Code"), "VS Code AppData"),
        ("Cursor AppData", os.path.join(home, "AppData", "Roaming", "Cursor"), "Cursor AppData"),
        ("Antigravity AppData", os.path.join(home, "AppData", "Roaming", "Antigravity"), "Antigravity AppData"),
    ]
    workspaces = []
    scratch_projects = []

    for label, path, kind in targets:
        if not os.path.exists(path):
            continue
        sz = dir_size_bytes(path, max_files=40000)
        sub_count = 0
        try:
            sub_count = len(os.listdir(path))
        except OSError:
            pass
        workspaces.append({
            "name": label,
            "kind": kind,
            "path": path,
            "size_bytes": sz,
            "size_mb": round(sz / (1024**2), 2),
            "size_gb": round(sz / (1024**3), 3),
            "items_count": sub_count,
        })

    # Inspect individual scratch projects inside .gemini/antigravity/scratch
    scratch_root = os.path.join(home, ".gemini", "antigravity", "scratch")
    if os.path.isdir(scratch_root):
        try:
            for e in os.scandir(scratch_root):
                if e.is_dir(follow_symlinks=False):
                    sz = dir_size_bytes(e.path, max_files=20000)
                    mt = int(e.stat().st_mtime)
                    age_d = int((time.time() - mt) / 86400)
                    has_git = os.path.exists(os.path.join(e.path, ".git"))
                    scratch_projects.append({
                        "name": e.name,
                        "path": e.path,
                        "size_mb": round(sz / (1024**2), 2),
                        "age_days": age_d,
                        "last_modified": datetime.fromtimestamp(mt, tz=timezone.utc).isoformat(),
                        "is_git_repo": has_git,
                        "status": "Active" if age_d <= 14 else ("Review Required" if age_d <= 60 else "Abandoned Candidate"),
                    })
        except OSError:
            pass
    scratch_projects.sort(key=lambda x: x["size_mb"], reverse=True)
    return {
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "workspaces": workspaces,
        "scratch_projects": scratch_projects,
        "total_ai_workspace_gb": round(sum(w["size_bytes"] for w in workspaces if w["kind"] != "Gemini / Antigravity Root") / (1024**3), 3),
    }


def inspect_dev_dependencies():
    home = os.path.expanduser("~")
    caches_spec = [
        ("npm cache", os.path.join(home, "AppData", "Local", "npm-cache"), "Reproducible"),
        ("pnpm store", os.path.join(home, "AppData", "Local", "pnpm", "store"), "Reproducible"),
        ("Yarn cache", os.path.join(home, "AppData", "Local", "Yarn", "Cache"), "Reproducible"),
        ("pip cache", os.path.join(home, "AppData", "Local", "pip", "cache"), "Reproducible"),
        ("uv cache", os.path.join(home, "AppData", "Local", "uv", "cache"), "Reproducible"),
        ("Bun cache", os.path.join(home, ".bun", "install", "cache"), "Reproducible"),
        ("Cargo registry cache", os.path.join(home, ".cargo", "registry"), "Reproducible"),
        ("NuGet packages cache", os.path.join(home, ".nuget", "packages"), "Reproducible"),
        ("Gradle cache", os.path.join(home, ".gradle", "caches"), "Reproducible"),
        ("HuggingFace Hub cache", os.path.join(home, ".cache", "huggingface"), "Reproducible (Large AI Models)"),
        ("Ollama models", os.path.join(home, ".ollama", "models"), "Reproducible (Large AI Models)"),
        ("PyTorch cache", os.path.join(home, ".cache", "torch"), "Reproducible"),
        ("Playwright browsers", os.path.join(home, "AppData", "Local", "ms-playwright"), "Reproducible"),
    ]
    caches = []
    for name, path, repro in caches_spec:
        if os.path.exists(path):
            sz = dir_size_bytes(path, max_files=50000)
            caches.append({
                "name": name,
                "path": path,
                "size_bytes": sz,
                "size_mb": round(sz / (1024**2), 2),
                "size_gb": round(sz / (1024**3), 3),
                "reproducibility": repro,
            })
    caches.sort(key=lambda x: x["size_bytes"], reverse=True)

    # Docker read-only inspection
    docker_info = {"available": False, "running": False, "summary": []}
    try:
        p = subprocess.run(["docker", "system", "df", "--format", "{{json .}}"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=10)
        if p.returncode == 0 and p.stdout.strip():
            docker_info["available"] = True
            docker_info["running"] = True
            for ln in p.stdout.strip().splitlines():
                try:
                    docker_info["summary"].append(json.loads(ln))
                except Exception:
                    pass
        else:
            docker_info["available"] = True
            docker_info["note"] = "Docker CLI installed, daemon not running"
    except Exception:
        docker_info["note"] = "Docker unavailable"

    # WSL read-only inspection
    wsl_info = {"available": False, "distros": []}
    try:
        p = subprocess.run(["wsl", "-l", "-v"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10)
        raw = p.stdout.decode("utf-16-le", errors="ignore").replace("\x00", "")
        if p.returncode == 0 and raw.strip():
            wsl_info["available"] = True
            for ln in raw.splitlines()[1:]:
                parts = ln.replace("*", "").split()
                if len(parts) >= 3:
                    wsl_info["distros"].append({"name": parts[0], "state": parts[1], "version": parts[2]})
    except Exception:
        pass

    return {
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "package_and_model_caches": caches,
        "total_reproducible_caches_gb": round(sum(c["size_bytes"] for c in caches) / (1024**3), 3),
        "docker": docker_info,
        "wsl": wsl_info,
    }


def main():
    print("[*] Discovering Git repositories across local drives...")
    raw_repos = find_git_repos()
    print(f"[*] Found {len(raw_repos)} .git entries; inspecting read-only metadata...")

    repos = []
    all_worktrees = []
    remote_map = defaultdict(list)

    for rpath, is_wt_file in raw_repos:
        if is_wt_file:
            # Secondary worktrees are captured via parent repo's `git worktree list`
            continue
        rinfo, wts = inspect_repo(rpath)
        repos.append(rinfo)
        all_worktrees.extend(wts)
        if rinfo["primary_remote"]:
            remote_map[rinfo["primary_remote"].lower().rstrip(".git")].append(rpath)

    duplicate_clones = [
        {"remote": rem, "count": len(paths), "paths": paths}
        for rem, paths in remote_map.items()
        if len(paths) >= 2
    ]

    now_iso = datetime.now(timezone.utc).isoformat()
    secondary_wts = [w for w in all_worktrees if not w["is_primary"]]
    inactive_wts = [w for w in secondary_wts if w["status"] in ("Inactive / Abandoned", "Completed (Merged)", "Missing / Orphaned")]

    git_out = {
        "generated_at": now_iso,
        "summary": {
            "total_repositories": len(repos),
            "total_storage_gb": round(sum(r["total_mb"] for r in repos) / 1024, 3),
            "dirty_repositories": sum(1 for r in repos if r["uncommitted_changes"] > 0 or r["untracked_files"] > 0),
            "unpushed_repositories": sum(1 for r in repos if r["unpushed_commits"] > 0),
            "total_stale_branches": sum(r["stale_branches_count"] for r in repos),
            "total_merged_branches": sum(r["merged_branches_count"] for r in repos),
            "total_gone_upstream_branches": sum(r["gone_upstream_count"] for r in repos),
            "total_stashes": sum(r["stash_count"] for r in repos),
            "duplicate_clones_count": len(duplicate_clones),
            "inactive_repos_count": sum(1 for r in repos if "Inactive" in r["activity_status"]),
        },
        "repositories": sorted(repos, key=lambda x: x["total_mb"], reverse=True),
        "duplicate_clones": duplicate_clones,
    }
    (DATA_DIR / "git_repos.json").write_text(json.dumps(git_out, indent=2), encoding="utf-8")

    wt_out = {
        "generated_at": now_iso,
        "summary": {
            "total_worktrees": len(all_worktrees),
            "secondary_worktrees": len(secondary_wts),
            "inactive_or_completed_worktrees": len(inactive_wts),
            "dirty_secondary_worktrees": sum(1 for w in secondary_wts if w["dirty_changes"] > 0 or w["untracked_files"] > 0),
            "secondary_storage_mb": round(sum(w["size_mb"] for w in secondary_wts), 2),
        },
        "worktrees": all_worktrees,
    }
    (DATA_DIR / "worktrees.json").write_text(json.dumps(wt_out, indent=2), encoding="utf-8")

    ai_out = inspect_ai_workspaces()
    (DATA_DIR / "ai_workspaces.json").write_text(json.dumps(ai_out, indent=2), encoding="utf-8")

    dev_out = inspect_dev_dependencies()
    (DATA_DIR / "dev_dependencies.json").write_text(json.dumps(dev_out, indent=2), encoding="utf-8")

    print(
        f"[OK] Git & Dev audit complete: {len(repos)} repos, {len(secondary_wts)} secondary worktrees "
        f"({len(inactive_wts)} inactive/completed), {dev_out['total_reproducible_caches_gb']} GB dev caches."
    )


if __name__ == "__main__":
    main()

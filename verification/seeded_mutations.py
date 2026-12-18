"""Seed known regressions in disposable source copies. A build failure never counts as detection."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MUTATIONS = [
    ("action/approval.rs", "if now >= deadline {", "if now > deadline {",
     "action::approval::tests::approval_checks_exact_ids_route_and_expiry_without_mutating"),
    ("action/receipts.rs", ".create_new(true)", ".create(true).truncate(true)",
     "action::receipts::tests::uncertain_effect_blocks_new_plan_and_success_allows_new_effect"),
    ("search.rs", "whole\n        .checked_mul(multiplier)", "Some(whole.wrapping_mul(multiplier))",
     "search::tests::fixed_width_limits_and_fractional_comparisons_match_integer_reference"),
    ("server/middleware.rs",
     't.eq_ignore_ascii_case("same-origin") || t.eq_ignore_ascii_case("none")',
     'true',
     "server::tests::middleware_blocks_same_site_api_and_missing_origin_on_browser_mutations"),
    ("cli/plan_store.rs",
     "if !mac_matches(&plan.mac, &expected_mac) {",
     "if false {",
     "cli::tests::persisted_plan_rejects_tampering_and_is_single_use_on_consume"),
]


def check(crate, tests, mutant=False):
    cmd = ["cargo", "test", "--locked", "--offline", "--lib", "--no-default-features",
           "--", "--exact", "--color", "never", *tests]
    run = subprocess.run(cmd, cwd=crate, capture_output=True, text=True, timeout=300)
    status = "FAILED" if mutant else "ok"
    if (run.returncode != 0) != mutant or not all(
            f"test {name} ... {status}" in run.stdout for name in tests):
        raise RuntimeError(f"Missing expected {status} for {tests}\n{run.stdout}\n{run.stderr}")


def main():
    os.environ.setdefault("CARGO_TARGET_DIR", str(ROOT / "rust-scanner" / "target"))
    with tempfile.TemporaryDirectory(prefix="atlas-regression-") as temp:
        base = Path(temp)
        crate = base / "rust-scanner"
        shutil.copytree(ROOT / "rust-scanner" / "src", crate / "src")
        for name in ("README.md", "llms.txt", "docs/AGENTS.md", "docs/skills/atlas/SKILL.md",
                     "rust-scanner/Cargo.toml", "rust-scanner/Cargo.lock", "rust-scanner/build.rs"):
            (base / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, base / name)
        check(crate, [m[3] for m in MUTATIONS])
        for path, old, new, test in MUTATIONS:
            file = crate / "src" / path
            original = file.read_text(encoding="utf-8")
            if original.count(old) != 1:
                raise RuntimeError(f"Update the fixture for {path}")
            file.write_text(original.replace(old, new), encoding="utf-8")
            try:
                check(crate, [test], mutant=True)
                print("Detected", path, flush=True)
            finally:
                file.write_text(original, encoding="utf-8")


if __name__ == "__main__":
    main()

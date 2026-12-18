"""Run the authored bit-vector check with Z3. Do not silently accept unknown."""
from pathlib import Path
import subprocess

file = Path(__file__).with_name("size.smt2")
run = subprocess.run(["z3", "-smt2", str(file)], check=True, text=True, capture_output=True, timeout=20)
print(run.stdout)
if run.stdout.splitlines()[:3] != ["sat", "unsat", "sat"]:
    raise SystemExit("Unexpected arithmetic proof result")

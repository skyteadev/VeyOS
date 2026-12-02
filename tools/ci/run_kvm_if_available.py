#!/usr/bin/env python3
"""Run the existing M19.2-A1 KVM matrix only on a genuinely accessible KVM host."""
from __future__ import annotations

import json
from pathlib import Path
import os
import stat
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "milestone19.2-a1-artifacts" / "smp-kvm"
OUT.mkdir(parents=True, exist_ok=True)
REPORT = OUT / "kvm-availability.json"


def main() -> int:
    device = Path("/dev/kvm")
    accessible = False
    try:
        info = device.stat()
        accessible = stat.S_ISCHR(info.st_mode) and os.access(device, os.R_OK | os.W_OK)
    except OSError:
        pass
    if not accessible:
        REPORT.write_text(json.dumps({
            "cases": [{"name": "kvm-availability", "status": "SKIP",
                       "reason": "/dev/kvm is not an accessible character device on this runner"}]
        }, indent=2) + "\n")
        print("SKIP: /dev/kvm is unavailable; TCG remains the mandatory baseline.")
        return 0

    command = [sys.executable, "milestone19.2-a1-artifacts/run_smp_kvm_matrix.py"]
    print("Running KVM matrix:", " ".join(command), flush=True)
    result = subprocess.run(command, cwd=ROOT, timeout=540)
    report = OUT / "kvm-availability.json"
    cases = []
    for path in sorted(OUT.rglob("*.json")):
        if path == report:
            continue
        try:
            value = json.loads(path.read_text())
        except (OSError, UnicodeError, json.JSONDecodeError):
            continue
        rows = value if isinstance(value, list) else value.get("cases", []) if isinstance(value, dict) else []
        cases.extend(row for row in rows if isinstance(row, dict) and row.get("status") in {"PASS", "FAIL", "SKIP"})
    status = "FAIL" if result.returncode else "PASS"
    REPORT.write_text(json.dumps({"cases": [{"name": "kvm-matrix", "status": status,
        "exit_code": result.returncode, "command": command}, *cases]}, indent=2) + "\n")
    return result.returncode


if __name__ == "__main__":
    raise SystemExit(main())

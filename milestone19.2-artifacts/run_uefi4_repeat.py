#!/usr/bin/env python3
"""Repeat the M19.1 UEFI 4-vCPU kernel-worker test on private media."""
import importlib.util
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "milestone19.2-artifacts" / "run_tcg_matrix.py"
spec = importlib.util.spec_from_file_location("m19_tcg", SCRIPT)
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
runner.BIOS = ROOT / "milestone19.2-artifacts" / "prerequisite-fixed" / "veyos-bios.img"
runner.UEFI = ROOT / "milestone19.2-artifacts" / "prerequisite-fixed" / "veyos-uefi.iso"
BASE = ROOT / "milestone19.2-artifacts" / "repeats"
rows = []
for i in range(10):
    runner.OUT = BASE / f"{i:02}"
    (runner.OUT / "serial").mkdir(parents=True, exist_ok=True)
    row = runner.run_case("uefi", 4)
    rows.append(row)
    print(json.dumps({"run": i + 1, "status": row["status"], "reason": row.get("reason")}), flush=True)
result = {
    "case": "uefi-4-vcpu-kernel-worker-stress",
    "accelerator": "TCG",
    "runs": rows,
    "summary": {
        "pass": sum(row["status"] == "PASS" for row in rows),
        "fail": sum(row["status"] == "FAIL" for row in rows),
        "skip": 0,
    },
}
(BASE / "uefi4-repeats.json").write_text(json.dumps(result, indent=2) + "\n")
print("SUMMARY " + json.dumps(result["summary"]))
if result["summary"]["fail"]:
    raise SystemExit(1)

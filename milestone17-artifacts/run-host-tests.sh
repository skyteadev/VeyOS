#!/usr/bin/env bash
set -euo pipefail
mkdir -p milestone17-artifacts
rustc --edition=2021 --test -C opt-level=2 tools/vdfs_host_tests.rs \
  -o milestone17-artifacts/vdfs-host-tests \
  2> milestone17-artifacts/host-compile-warnings.log
RUST_MIN_STACK=16777216 timeout 60 milestone17-artifacts/vdfs-host-tests \
  --test-threads=1 --nocapture > milestone17-artifacts/host-tests.log 2>&1
python3 -m unittest tools/test_vdfs_check.py -v \
  > milestone17-artifacts/checker-tests.log 2>&1
python3 - <<'PY'
import importlib.util, json
from pathlib import Path
spec = importlib.util.spec_from_file_location("vdfs_check", "tools/vdfs_check.py")
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)
image_path = Path("milestone16-artifacts/persist-e2e-final.img")
if not image_path.is_file():
    # Clean CI runs produce a fresh disposable v1 persistence image first.
    image_path = Path("milestone17-artifacts/persist-e2e.img")
if not image_path.is_file():
    raise SystemExit("valid disposable VDFS image missing; run the persistence test before host image checking")
image = image_path.read_bytes()
report = checker.check_image(image)
if report["status"] != "clean":
    raise SystemExit(f"valid M16 image rejected: {report['errors']}")
Path("milestone17-artifacts/fsck-valid-m16-readonly.json").write_text(
    json.dumps(report, indent=2) + "\n"
)
PY
python3 - <<'PY'
import json, re
from pathlib import Path
log = Path("milestone17-artifacts/host-tests.log").read_text()
scenarios = []
for operation, boundaries, rejected in re.findall(
    r"\[M17_CRASH\] operation=(\w+) boundaries=(\d+) safe_rejections=(\d+)", log
):
    scenarios.append({"operation": operation, "boundary_points": int(boundaries),
                      "safe_rejections": int(rejected),
                      "status": "PASS" if boundaries == rejected else "FAIL"})
if len(scenarios) != 6 or any(item["status"] != "PASS" for item in scenarios):
    raise SystemExit("crash matrix evidence missing or failed")
flush_match = re.search(
    r"\[M17_FLUSH_CUT\] operation=(\w+) boundaries=(\d+) rejected=(\d+) validated_clean=(\d+)", log
)
if not flush_match:
    raise SystemExit("unmount flush-boundary evidence missing")
flush_operation, flush_boundaries, flush_rejected, flush_clean = flush_match.groups()
flush_boundary = {"operation": flush_operation, "boundary_points": int(flush_boundaries),
                  "rejected_dirty": int(flush_rejected),
                  "validated_clean": int(flush_clean), "status": "PASS"
                  if int(flush_rejected) == 3 and int(flush_clean) == 2 else "FAIL"}
if flush_boundary["status"] != "PASS":
    raise SystemExit(f"unmount flush-boundary mismatch: {flush_boundary}")
Path("milestone17-artifacts/crash-consistency.json").write_text(
    json.dumps({"model": "memory block device; operation boundary power-cut; remount must reject dirty VDFS v1",
                "status": "PASS", "scenarios": scenarios,
                "unmount_flush_boundaries": flush_boundary,
                "guarantee": "Interrupted mounted operations are rejected; unmount flush ordering is checked at whole-operation boundaries; no replay or automatic repair is claimed."}, indent=2) + "\n"
)
required = [
    "injects_failure_on_exact_operation_and_keeps_trace",
    "injects_lba_and_flush_failures",
    "simulated_power_loss_stops_all_later_operations",
    "deterministic_completion_delay_is_bounded_and_traced",
    "crash_boundaries_leave_filesystem_rejected_not_silently_repaired",
    "vdfs_sync_propagates_write_and_flush_failures",
    "file_data_write_failure_propagates_and_unclean_image_is_rejected",
    "unmount_crash_boundaries_preserve_flush_before_clean_ordering",
]
missing = [case for case in required if case not in log]
if missing:
    raise SystemExit(f"fault injection tests missing: {missing}")
faults = {
    "status": "PASS",
    "deterministic_seed": "0x175eed for randomized VDFS data test",
    "cases": [
        {"case": "nth write failure", "status": "PASS", "evidence": required[0]},
        {"case": "selected-LBA read failure", "status": "PASS", "evidence": required[1]},
        {"case": "flush failure", "status": "PASS", "evidence": required[1]},
        {"case": "VDFS read/write/flush error propagation", "status": "PASS", "evidence": required[5]},
        {"case": "file data write error leaves dirty image rejected", "status": "PASS",
         "evidence": required[6]},
        {"case": "bounded deterministic delay", "status": "PASS", "evidence": required[3]},
        {"case": "power loss poisons subsequent operations", "status": "PASS", "evidence": required[2]},
        {"case": "between-operation crash cuts for create/overwrite/append/truncate/mkdir/delete",
         "status": "PASS", "evidence": "crash-consistency.json"},
        {"case": "unmount metadata flush / clean-marker operation boundaries",
         "status": "PASS", "evidence": "crash-consistency.json"},
        {"case": "partial block operation", "status": "SKIP",
         "reason": "BlockDevice returns only whole-operation Result; no byte-count/partial completion contract exists."},
    ],
}
Path("milestone17-artifacts/fault-matrix.json").write_text(
    json.dumps(faults, indent=2) + "\n"
)
PY
echo "M17 host VDFS tests and read-only checker completed"

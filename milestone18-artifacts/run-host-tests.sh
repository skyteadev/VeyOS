#!/usr/bin/env bash
set -euo pipefail
mkdir -p milestone18-artifacts
rustc --edition=2021 --test -C opt-level=2 tools/vdfs_host_tests.rs \
  -o milestone18-artifacts/vdfs-host-tests \
  2> milestone18-artifacts/host-compile-warnings.log
RUST_MIN_STACK=16777216 timeout 120 milestone18-artifacts/vdfs-host-tests \
  --test-threads=1 --nocapture > milestone18-artifacts/host-tests.log 2>&1
python3 -m unittest tools/test_vdfs_check.py -v \
  > milestone18-artifacts/checker-tests.log 2>&1
python3 - <<'PY'
import importlib.util, json
from pathlib import Path
spec = importlib.util.spec_from_file_location("vdfs_check", "tools/vdfs_check.py")
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)
results = {}
for name in ("m18-bios-seeded.img", "m18-uefi-seeded.img"):
    path = Path("milestone18-artifacts") / name
    if not path.exists():
        results[name] = {"status": "SKIP", "reason": "QEMU persistence artifact not present"}
        continue
    report = checker.check_image(path.read_bytes())
    results[name] = {"status": "PASS" if report["status"] == "clean" and report["version"] == 2 else "FAIL",
                     "filesystem_status": report["status"], "version": report["version"],
                     "errors": report["errors"]}
    (Path("milestone18-artifacts") / f"{path.stem}-host-check.json").write_text(json.dumps(report, indent=2) + "\n")
if any(v["status"] == "FAIL" for v in results.values()):
    raise SystemExit("host checker rejected M18 persistence image")
Path("milestone18-artifacts/host-image-checks.json").write_text(json.dumps(results, indent=2) + "\n")
PY
echo "M18 host journal tests and read-only checker completed"

#!/usr/bin/env bash
set -euo pipefail
out=milestone19.1-artifacts
rustc --edition=2021 --test -C opt-level=2 tools/vdfs_host_tests.rs \
  -o "$out/vdfs-host-tests" 2> "$out/vdfs-host-compile-warnings.log"
RUST_MIN_STACK=16777216 timeout 120 "$out/vdfs-host-tests" \
  --test-threads=1 --nocapture > "$out/vdfs-host-tests.log" 2>&1
python3 -m unittest tools/test_vdfs_check.py -v > "$out/vdfs-checker-tests.log" 2>&1
python3 - <<'PY'
import importlib.util, json
from pathlib import Path
root = Path.cwd()
spec = importlib.util.spec_from_file_location("vdfs_check", root / "tools/vdfs_check.py")
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)
result = {}
for name in ("m18-bios-seeded.img", "m18-uefi-seeded.img"):
    image = root / "milestone18-artifacts" / name
    if not image.exists():
        result[name] = {"status": "SKIP", "reason": "M18 image artifact not present"}
        continue
    checked = checker.check_image(image.read_bytes())
    result[name] = {"status": "PASS" if checked["status"] == "clean" and checked["version"] == 2 else "FAIL",
                    "filesystem_status": checked["status"], "version": checked["version"],
                    "errors": checked["errors"]}
Path("milestone19.1-artifacts/m18-image-checks.json").write_text(json.dumps(result, indent=2) + "\n")
if any(row["status"] == "FAIL" for row in result.values()):
    raise SystemExit("existing M18 seeded image rejected by read-only checker")
PY
echo "M19.1 private VDFS host tests and read-only M18 image checks completed"

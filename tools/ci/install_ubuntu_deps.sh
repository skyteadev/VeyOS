#!/usr/bin/env bash
set -euo pipefail

sudo apt-get update
sudo apt-get install --no-install-recommends -y \
  build-essential ca-certificates curl dosfstools git golang-go jq llvm make mtools nasm \
  ovmf python3 python3-pip qemu-system-x86 qemu-utils xorriso

TOOL_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OVMF_INFO="$(python3 "$TOOL_DIR/resolve_ovmf.py")"
OVMF_MODE="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["mode"])' <<<"$OVMF_INFO")"
if [[ "$OVMF_MODE" == "bios" ]]; then
  OVMF="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["firmware"])' <<<"$OVMF_INFO")"
  export OVMF
  echo "QEMU UEFI firmware: combined image $OVMF ($(stat -c '%s bytes' "$OVMF"))"
  if [[ -n "${GITHUB_ENV:-}" ]]; then echo "OVMF=$OVMF" >> "$GITHUB_ENV"; fi
else
  OVMF_CODE="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["code"])' <<<"$OVMF_INFO")"
  OVMF_VARS="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["vars_template"])' <<<"$OVMF_INFO")"
  export OVMF_CODE OVMF_VARS
  echo "QEMU UEFI firmware: pflash CODE=$OVMF_CODE VARS-template=$OVMF_VARS"
  if [[ -n "${GITHUB_ENV:-}" ]]; then
    echo "OVMF_CODE=$OVMF_CODE" >> "$GITHUB_ENV"
    echo "OVMF_VARS=$OVMF_VARS" >> "$GITHUB_ENV"
  fi
fi

# Validate the same split/combined firmware form the test commands will use.
python3 - "$TOOL_DIR" <<'PY'
import sys
import subprocess
sys.path.insert(0, sys.argv[1])
from qemu_uefi import firmware_args

command = ["qemu-system-x86_64", "-machine", "q35", "-accel", "tcg",
           *firmware_args("firmware-probe"), "-nodefaults", "-display", "none",
           "-serial", "none", "-monitor", "none", "-S"]
process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
try:
    code = process.wait(timeout=2)
except subprocess.TimeoutExpired:
    process.terminate()
    try:
        process.wait(timeout=2)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=2)
    print("Validated QEMU TCG UEFI firmware load with configured flash layout")
else:
    stderr = process.stderr.read().decode(errors="replace")
    if code != 0:
        raise SystemExit(f"QEMU rejected firmware {firmware} (exit {code}): {stderr}")
    raise SystemExit("QEMU firmware probe exited unexpectedly before its timeout")
PY

for tool in nasm llvm-objcopy mkfs.fat mmd mcopy xorriso qemu-system-x86_64 qemu-img; do
  command -v "$tool" >/dev/null || { echo "required executable missing: $tool" >&2; exit 1; }
done

#!/usr/bin/env bash
set -euo pipefail

sudo apt-get update
sudo apt-get install --no-install-recommends -y \
  build-essential ca-certificates curl dosfstools git golang-go jq llvm make mtools nasm \
  ovmf python3 python3-pip qemu-system-x86 qemu-utils xorriso

TOOL_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OVMF="$(python3 "$TOOL_DIR/resolve_ovmf.py")"
ovmf_compat=/usr/share/edk2/x64/OVMF.4m.fd
if [[ ! -e "$ovmf_compat" && ! -L "$ovmf_compat" ]]; then
  sudo install -d /usr/share/edk2/x64
  sudo ln -s "$OVMF" "$ovmf_compat"
fi
if [[ ! -f "$ovmf_compat" || ! -r "$ovmf_compat" ]]; then
  echo "The repository's OVMF path is occupied by an invalid file; refusing to replace it: $ovmf_compat" >&2
  ls -ld "$ovmf_compat" >&2 || true
  exit 1
fi
OVMF="$ovmf_compat"
export OVMF
echo "QEMU UEFI firmware: $(readlink -f "$OVMF") ($(stat -c '%s bytes' "$OVMF"))"
if [[ -n "${GITHUB_ENV:-}" ]]; then echo "OVMF=$OVMF" >> "$GITHUB_ENV"; fi

# The Ubuntu package exposes CODE and VARS separately. Resolve and validate a
# combined image in a temporary path instead of trusting a similarly named
# firmware stub or changing package-owned files.
python3 - "$OVMF" <<'PY'
import subprocess
import sys

firmware = sys.argv[1]
command = ["qemu-system-x86_64", "-machine", "q35", "-accel", "tcg",
           "-bios", firmware, "-nodefaults", "-display", "none",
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
    print(f"Validated QEMU TCG firmware load: {firmware}")
else:
    stderr = process.stderr.read().decode(errors="replace")
    if code != 0:
        raise SystemExit(f"QEMU rejected firmware {firmware} (exit {code}): {stderr}")
    raise SystemExit("QEMU firmware probe exited unexpectedly before its timeout")
PY

for tool in nasm llvm-objcopy mkfs.fat mmd mcopy xorriso qemu-system-x86_64 qemu-img; do
  command -v "$tool" >/dev/null || { echo "required executable missing: $tool" >&2; exit 1; }
done

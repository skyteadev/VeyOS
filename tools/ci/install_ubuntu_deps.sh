#!/usr/bin/env bash
set -euo pipefail

sudo apt-get update
sudo apt-get install --no-install-recommends -y \
  build-essential ca-certificates curl dosfstools git golang-go jq llvm make mtools nasm \
  ovmf python3 python3-pip qemu-system-x86 qemu-utils xorriso

# Repository QEMU scripts use the Arch package's conventional OVMF path. On
# Ubuntu, point that compatibility path at the packaged firmware only when the
# current path is not already a readable regular file; never replace a file.
ovmf_compat=/usr/share/edk2/x64/OVMF.4m.fd
if [[ -e "$ovmf_compat" ]]; then
  if [[ ! -f "$ovmf_compat" || ! -r "$ovmf_compat" ]]; then
    echo "OVMF compatibility path exists but is not a readable firmware file: $ovmf_compat" >&2
    ls -ld "$ovmf_compat" >&2 || true
    exit 1
  fi
else
  candidate=""
  for path in /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd; do
    if [[ -f "$path" && -r "$path" ]]; then candidate="$path"; break; fi
  done
  if [[ -z "$candidate" ]]; then
    echo "OVMF firmware package did not install a supported firmware image" >&2
    exit 1
  fi
  sudo install -d /usr/share/edk2/x64
  sudo ln -s "$candidate" "$ovmf_compat"
fi
echo "QEMU UEFI firmware: $(readlink -f "$ovmf_compat") ($(stat -c '%s bytes' "$ovmf_compat"))"

# Validate that the installed QEMU can actually load this firmware. -S keeps
# the guest stopped at reset; the process is terminated after a bounded probe.
python3 - "$ovmf_compat" <<'PY'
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

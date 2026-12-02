#!/usr/bin/env bash
set -euo pipefail

sudo apt-get update
sudo apt-get install --no-install-recommends -y \
  build-essential ca-certificates curl dosfstools git golang-go jq llvm make mtools nasm \
  ovmf python3 python3-pip qemu-system-x86 qemu-utils xorriso

# Repository scripts use the Arch package's conventional OVMF location. Alias
# Ubuntu 24.04's packaged code image without replacing any firmware file.
if [[ ! -e /usr/share/edk2/x64/OVMF.4m.fd ]]; then
  candidate=""
  for path in /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd; do
    if [[ -f "$path" ]]; then candidate="$path"; break; fi
  done
  if [[ -z "$candidate" ]]; then
    echo "OVMF firmware package did not install a supported firmware image" >&2
    exit 1
  fi
  sudo install -d /usr/share/edk2/x64
  sudo ln -s "$candidate" /usr/share/edk2/x64/OVMF.4m.fd
fi

for tool in nasm llvm-objcopy mkfs.fat mmd mcopy xorriso qemu-system-x86_64 qemu-img; do
  command -v "$tool" >/dev/null || { echo "required executable missing: $tool" >&2; exit 1; }
done

#!/usr/bin/env bash
set -euo pipefail
out=graphics-g3.1-artifacts/iso
mkdir -p "$out/root/EFI/BOOT" "$out/root/drivers"
dd if=/dev/zero of="$out/efi.img" bs=1M count=32 status=none
mkfs.fat -n VEYOS "$out/efi.img" >/dev/null
mmd -i "$out/efi.img" ::/EFI ::/EFI/BOOT ::/drivers
mcopy -i "$out/efi.img" uefi_loader/target/x86_64-unknown-uefi/release/uefi-loader.efi ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$out/efi.img" kernel/target/x86_64-veyos/release/veyos-kernel ::/kernel.elf
mcopy -i "$out/efi.img" build/drivers/demo.adrv ::/drivers/demo.adrv
cp "$out/efi.img" "$out/root/EFI/BOOT/efi.img"
cp uefi_loader/target/x86_64-unknown-uefi/release/uefi-loader.efi "$out/root/EFI/BOOT/BOOTX64.EFI"
cp kernel/target/x86_64-veyos/release/veyos-kernel "$out/root/kernel.elf"
xorriso -as mkisofs -iso-level 3 -full-iso9660-filenames \
  -o "$out/veyos.iso" -e EFI/BOOT/efi.img -no-emul-boot "$out/root"

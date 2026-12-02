#!/bin/bash
set -eu
artifact_dir=graphics-g0.1-artifacts/iso
mkdir -p "$artifact_dir/root/EFI/BOOT" "$artifact_dir/root/drivers"
dd if=/dev/zero of="$artifact_dir/efi.img" bs=1M count=32 status=none
mkfs.fat -n VEYOS "$artifact_dir/efi.img"
mmd -i "$artifact_dir/efi.img" ::/EFI ::/EFI/BOOT ::/drivers
mcopy -i "$artifact_dir/efi.img" uefi_loader/target/x86_64-unknown-uefi/release/uefi-loader.efi ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$artifact_dir/efi.img" kernel/target/x86_64-veyos/release/veyos-kernel ::/kernel.elf
mcopy -i "$artifact_dir/efi.img" build/drivers/demo.adrv ::/drivers/demo.adrv
cp "$artifact_dir/efi.img" "$artifact_dir/root/EFI/BOOT/efi.img"
cp uefi_loader/target/x86_64-unknown-uefi/release/uefi-loader.efi "$artifact_dir/root/EFI/BOOT/BOOTX64.EFI"
cp kernel/target/x86_64-veyos/release/veyos-kernel "$artifact_dir/root/kernel.elf"
xorriso -as mkisofs -iso-level 3 -full-iso9660-filenames -o "$artifact_dir/veyos.iso" -e EFI/BOOT/efi.img -no-emul-boot "$artifact_dir/root"

#!/usr/bin/env python3
"""Build isolated M19.2-A.1 BIOS and UEFI media from current workspace outputs."""
from pathlib import Path
import argparse
import subprocess

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "milestone19.2-a1-artifacts"
DEFAULT_KERNEL_ELF = Path("/tmp/veyos-m19.2-a1-target/x86_64-veyos/release/veyos-kernel")
UEFI_EFI = ROOT / "uefi_loader/target/x86_64-unknown-uefi/release/uefi-loader.efi"
OVMF = Path("/usr/share/edk2/x64/OVMF.4m.fd")

def run(*args):
    subprocess.run([str(x) for x in args], cwd=ROOT, check=True)

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--kernel-elf", type=Path, default=DEFAULT_KERNEL_ELF)
    parser.add_argument("--out-dir", type=Path, default=OUT / "media")
    args = parser.parse_args()
    kernel_elf = args.kernel_elf.resolve()
    out = args.out_dir.resolve()
    for p in (kernel_elf, UEFI_EFI, OVMF):
        if not p.is_file():
            raise SystemExit(f"required build input missing: {p}")
    out.mkdir(parents=True, exist_ok=True)
    kernel_bin, boot, stage2 = out / "kernel.bin", out / "boot.bin", out / "stage2.bin"
    run("llvm-objcopy", "-O", "binary", kernel_elf, kernel_bin)
    run("nasm", "-f", "bin", ROOT / "bootloader/boot.asm", "-o", boot)
    run("nasm", "-f", "bin", ROOT / "bootloader/stage2.asm", "-o", stage2)
    bios = out / "veyos-bios.img"
    run("python3", ROOT / "tools/package_bios.py", "--boot", boot, "--stage2", stage2,
        "--kernel", kernel_bin, "--kernel-elf", kernel_elf, "--output", bios)

    # Fresh private FAT32 image: no existing media or disk image is modified.
    fat = out / "uefi-fat.img"
    with fat.open("wb") as f:
        f.truncate(31 * 1024 * 1024)
    # Match the established small FAT ESP (FAT16); FAT32 at this size is below
    # its minimum cluster-count recommendation and OVMF may reject it.
    run("mkfs.fat", fat)
    run("mmd", "-i", fat, "::/EFI", "::/EFI/BOOT")
    run("mcopy", "-i", fat, UEFI_EFI, "::/EFI/BOOT/BOOTX64.EFI")
    run("mcopy", "-i", fat, kernel_elf, "::/kernel.elf")
    iso = out / "veyos-uefi.iso"
    # Use the repository's known hybrid ISO layout: EFI binary plus a FAT EFI system image.
    root = out / "iso-root"
    boot_dir = root / "EFI/BOOT"
    boot_dir.mkdir(parents=True, exist_ok=True)
    (boot_dir / "BOOTX64.EFI").write_bytes(UEFI_EFI.read_bytes())
    (boot_dir / "efi.img").write_bytes(fat.read_bytes())
    (root / "kernel.elf").write_bytes(kernel_elf.read_bytes())
    run("xorriso", "-as", "mkisofs", "-iso-level", "3", "-full-iso9660-filenames",
        "-o", iso, "-e", "EFI/BOOT/efi.img", "-no-emul-boot", root)
    print(f"kernel_elf_bytes={kernel_elf.stat().st_size}")
    print(f"kernel_flat_bytes={kernel_bin.stat().st_size}")
    print(f"bios_image={bios}")
    print(f"uefi_iso={iso}")

if __name__ == "__main__":
    main()

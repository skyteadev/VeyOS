#!/usr/bin/env python3
"""Package the just-built M19.2-A kernel into isolated BIOS/UEFI QEMU media."""
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "milestone19.2-a-artifacts" / "media"
KERNEL = Path("/tmp/veyos-m19.2a-target/x86_64-veyos/release/veyos-kernel")
BASE_EFI = ROOT / "milestone19.2-artifacts/prerequisite-fixed/iso/efi.img"
BASE_LOADER = ROOT / "milestone19.2-artifacts/prerequisite-fixed/iso/root/EFI/BOOT/BOOTX64.EFI"


def run(*args: str) -> None:
    subprocess.run(args, cwd=ROOT, check=True)


def main() -> None:
    if not KERNEL.is_file() or not BASE_EFI.is_file() or not BASE_LOADER.is_file():
        raise SystemExit("missing built kernel or previously verified UEFI loader/media input")
    OUT.mkdir(parents=True, exist_ok=True)
    kernel_bin = OUT / "kernel.bin"
    run("llvm-objcopy", "-O", "binary", str(KERNEL), str(kernel_bin))
    if kernel_bin.stat().st_size > 589_824:
        raise SystemExit("flat kernel exceeds BIOS loader limit")
    boot = OUT / "boot.bin"
    run("nasm", "-f", "bin", "bootloader/boot.asm", "-o", str(boot))
    with (OUT / "veyos-bios.img").open("wb") as image:
        image.write(boot.read_bytes())
        image.write(kernel_bin.read_bytes())
        image.truncate(1440 * 1024)

    efi_img = OUT / "uefi.img"
    shutil.copyfile(BASE_EFI, efi_img)
    run("mcopy", "-o", "-i", str(efi_img), str(KERNEL), "::/kernel.elf")
    iso_root = OUT / "iso"
    boot_dir = iso_root / "EFI" / "BOOT"
    boot_dir.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(BASE_LOADER, boot_dir / "BOOTX64.EFI")
    shutil.copyfile(efi_img, boot_dir / "efi.img")
    run("xorriso", "-as", "mkisofs", "-iso-level", "3", "-full-iso9660-filenames",
        "-o", str(OUT / "veyos-uefi.iso"), "-e", "EFI/BOOT/efi.img",
        "-no-emul-boot", str(iso_root))
    print(f"BIOS raw kernel bytes: {kernel_bin.stat().st_size}")
    print(f"Private media: {OUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()

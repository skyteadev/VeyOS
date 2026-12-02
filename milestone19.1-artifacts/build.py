#!/usr/bin/env python3
"""Package BIOS and UEFI boot media into M19.1's private artifact directory."""
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "milestone19.1-artifacts"
ISO_ROOT = OUT / "iso" / "root"


def run(*args: str) -> None:
    subprocess.run(args, cwd=ROOT, check=True)


def main() -> None:
    (OUT / "serial").mkdir(parents=True, exist_ok=True)
    boot = OUT / "boot.bin"
    run("nasm", "-f", "bin", "bootloader/boot.asm", "-o", str(boot))
    kernel_bin = ROOT / "build/kernel.bin"
    if kernel_bin.stat().st_size > 589_824:
        raise SystemExit(f"kernel exceeds BIOS load limit: {kernel_bin.stat().st_size}")
    bios = OUT / "veyos-bios.img"
    with bios.open("wb") as image:
        image.write(boot.read_bytes())
        image.write(kernel_bin.read_bytes())
        image.truncate(1440 * 1024)

    efi_bin = ROOT / "uefi_loader/target/x86_64-unknown-uefi/release/uefi-loader.efi"
    kernel_elf = ROOT / "kernel/target/x86_64-veyos/release/veyos-kernel"
    driver = ROOT / "build/drivers/demo.adrv"
    (ISO_ROOT / "EFI/BOOT").mkdir(parents=True, exist_ok=True)
    (ISO_ROOT / "drivers").mkdir(parents=True, exist_ok=True)
    (ISO_ROOT / "EFI/BOOT/BOOTX64.EFI").write_bytes(efi_bin.read_bytes())
    (ISO_ROOT / "kernel.elf").write_bytes(kernel_elf.read_bytes())
    (ISO_ROOT / "drivers/demo.adrv").write_bytes(driver.read_bytes())

    efi_img = OUT / "iso/efi.img"
    efi_img.parent.mkdir(parents=True, exist_ok=True)
    with efi_img.open("wb") as image:
        image.truncate(32 * 1024 * 1024)
    run("mkfs.fat", "-n", "VEYOS", str(efi_img))
    run("mmd", "-i", str(efi_img), "::/EFI", "::/EFI/BOOT", "::/drivers")
    run("mcopy", "-i", str(efi_img), str(efi_bin), "::/EFI/BOOT/BOOTX64.EFI")
    run("mcopy", "-i", str(efi_img), str(kernel_elf), "::/kernel.elf")
    run("mcopy", "-i", str(efi_img), str(driver), "::/drivers/demo.adrv")
    (ISO_ROOT / "EFI/BOOT/efi.img").write_bytes(efi_img.read_bytes())
    run(
        "xorriso", "-as", "mkisofs", "-iso-level", "3", "-full-iso9660-filenames",
        "-o", str(OUT / "veyos-uefi.iso"), "-e", "EFI/BOOT/efi.img",
        "-no-emul-boot", str(ISO_ROOT),
    )
    print(f"BIOS image: {bios.relative_to(ROOT)} ({kernel_bin.stat().st_size} byte kernel)")
    print(f"UEFI ISO: {(OUT / 'veyos-uefi.iso').relative_to(ROOT)}")


if __name__ == "__main__":
    main()

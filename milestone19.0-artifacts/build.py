#!/usr/bin/env python3
"""Build M19 BIOS and UEFI boot media only inside this artifact directory."""
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "milestone19.0-artifacts"
ISO = OUT / "iso"
ROOTFS = ISO / "root"


def run(*args: str) -> None:
    subprocess.run(args, cwd=ROOT, check=True)


def main() -> None:
    (OUT / "serial").mkdir(parents=True, exist_ok=True)
    (ROOTFS / "EFI" / "BOOT").mkdir(parents=True, exist_ok=True)
    (ROOTFS / "drivers").mkdir(parents=True, exist_ok=True)

    boot = OUT / "boot.bin"
    bios = OUT / "veyos-bios.img"
    run("nasm", "-f", "bin", "bootloader/boot.asm", "-o", str(boot))
    with bios.open("wb") as image:
        image.write(boot.read_bytes())
        image.write((ROOT / "build/kernel.bin").read_bytes())
    with bios.open("r+b") as image:
        image.truncate(1440 * 1024)

    efi_bin = ROOT / "uefi_loader/target/x86_64-unknown-uefi/release/uefi-loader.efi"
    kernel_elf = ROOT / "kernel/target/x86_64-veyos/release/veyos-kernel"
    driver = ROOT / "build/drivers/demo.adrv"
    (ROOTFS / "EFI" / "BOOT" / "BOOTX64.EFI").write_bytes(efi_bin.read_bytes())
    (ROOTFS / "kernel.elf").write_bytes(kernel_elf.read_bytes())
    (ROOTFS / "drivers" / "demo.adrv").write_bytes(driver.read_bytes())

    efi_img = ISO / "efi.img"
    with efi_img.open("wb") as image:
        image.truncate(32 * 1024 * 1024)
    run("mkfs.fat", "-n", "VEYOS", str(efi_img))
    run("mmd", "-i", str(efi_img), "::/EFI", "::/EFI/BOOT", "::/drivers")
    run("mcopy", "-i", str(efi_img), str(efi_bin), "::/EFI/BOOT/BOOTX64.EFI")
    run("mcopy", "-i", str(efi_img), str(kernel_elf), "::/kernel.elf")
    run("mcopy", "-i", str(efi_img), str(driver), "::/drivers/demo.adrv")
    (ROOTFS / "EFI" / "BOOT" / "efi.img").write_bytes(efi_img.read_bytes())
    run(
        "xorriso", "-as", "mkisofs", "-iso-level", "3", "-full-iso9660-filenames",
        "-o", str(OUT / "veyos-uefi.iso"), "-e", "EFI/BOOT/efi.img",
        "-no-emul-boot", str(ROOTFS),
    )
    print(f"BIOS image: {bios.relative_to(ROOT)}")
    print(f"UEFI ISO: {OUT.joinpath('veyos-uefi.iso').relative_to(ROOT)}")


if __name__ == "__main__":
    main()

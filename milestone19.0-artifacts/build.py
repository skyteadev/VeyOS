#!/usr/bin/env python3
"""Build M19 BIOS and UEFI boot media only inside this artifact directory."""
from pathlib import Path
import argparse
import subprocess

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = ROOT / "milestone19.0-artifacts"


def run(*args: str) -> None:
    subprocess.run(args, cwd=ROOT, check=True)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--out-dir", type=Path, default=DEFAULT_OUT,
                        help="media output directory (defaults to the milestone evidence directory)")
    out = parser.parse_args().out_dir.resolve()
    iso = out / "iso"
    rootfs = iso / "root"
    (out / "serial").mkdir(parents=True, exist_ok=True)
    (rootfs / "EFI" / "BOOT").mkdir(parents=True, exist_ok=True)
    (rootfs / "drivers").mkdir(parents=True, exist_ok=True)

    boot = out / "boot.bin"
    stage2 = out / "stage2.bin"
    bios = out / "veyos-bios.img"
    run("nasm", "-f", "bin", "bootloader/boot.asm", "-o", str(boot))
    run("nasm", "-f", "bin", "bootloader/stage2.asm", "-o", str(stage2))
    run("python3", "tools/package_bios.py", "--boot", str(boot), "--stage2", str(stage2),
        "--kernel", "build/kernel.bin", "--kernel-elf",
        "kernel/target/x86_64-veyos/release/veyos-kernel", "--output", str(bios))

    efi_bin = ROOT / "uefi_loader/target/x86_64-unknown-uefi/release/uefi-loader.efi"
    kernel_elf = ROOT / "kernel/target/x86_64-veyos/release/veyos-kernel"
    driver = ROOT / "build/drivers/demo.adrv"
    (rootfs / "EFI" / "BOOT" / "BOOTX64.EFI").write_bytes(efi_bin.read_bytes())
    (rootfs / "kernel.elf").write_bytes(kernel_elf.read_bytes())
    (rootfs / "drivers" / "demo.adrv").write_bytes(driver.read_bytes())

    efi_img = iso / "efi.img"
    with efi_img.open("wb") as image:
        image.truncate(32 * 1024 * 1024)
    run("mkfs.fat", "-n", "VEYOS", str(efi_img))
    run("mmd", "-i", str(efi_img), "::/EFI", "::/EFI/BOOT", "::/drivers")
    run("mcopy", "-i", str(efi_img), str(efi_bin), "::/EFI/BOOT/BOOTX64.EFI")
    run("mcopy", "-i", str(efi_img), str(kernel_elf), "::/kernel.elf")
    run("mcopy", "-i", str(efi_img), str(driver), "::/drivers/demo.adrv")
    (rootfs / "EFI" / "BOOT" / "efi.img").write_bytes(efi_img.read_bytes())
    run(
        "xorriso", "-as", "mkisofs", "-iso-level", "3", "-full-iso9660-filenames",
        "-o", str(out / "veyos-uefi.iso"), "-e", "EFI/BOOT/efi.img",
        "-no-emul-boot", str(rootfs),
    )
    print(f"BIOS image: {bios}")
    print(f"UEFI ISO: {out / 'veyos-uefi.iso'}")


if __name__ == "__main__":
    main()

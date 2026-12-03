#!/usr/bin/env python3
"""Package BIOS and UEFI boot media into M19.1's private artifact directory."""
from pathlib import Path
import argparse
import subprocess

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = ROOT / "milestone19.1-artifacts"


def run(*args: str) -> None:
    subprocess.run(args, cwd=ROOT, check=True)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--out-dir", type=Path, default=DEFAULT_OUT,
                        help="media output directory (defaults to the milestone evidence directory)")
    out = parser.parse_args().out_dir.resolve()
    iso_root = out / "iso" / "root"
    (out / "serial").mkdir(parents=True, exist_ok=True)
    boot = out / "boot.bin"
    stage2 = out / "stage2.bin"
    run("nasm", "-f", "bin", "bootloader/boot.asm", "-o", str(boot))
    run("nasm", "-f", "bin", "bootloader/stage2.asm", "-o", str(stage2))
    kernel_bin = ROOT / "build/kernel.bin"
    bios = out / "veyos-bios.img"
    run("python3", "tools/package_bios.py", "--boot", str(boot), "--stage2", str(stage2),
        "--kernel", str(kernel_bin), "--kernel-elf",
        "kernel/target/x86_64-veyos/release/veyos-kernel", "--output", str(bios))

    efi_bin = ROOT / "uefi_loader/target/x86_64-unknown-uefi/release/uefi-loader.efi"
    kernel_elf = ROOT / "kernel/target/x86_64-veyos/release/veyos-kernel"
    driver = ROOT / "build/drivers/demo.adrv"
    (iso_root / "EFI/BOOT").mkdir(parents=True, exist_ok=True)
    (iso_root / "drivers").mkdir(parents=True, exist_ok=True)
    (iso_root / "EFI/BOOT/BOOTX64.EFI").write_bytes(efi_bin.read_bytes())
    (iso_root / "kernel.elf").write_bytes(kernel_elf.read_bytes())
    (iso_root / "drivers/demo.adrv").write_bytes(driver.read_bytes())

    efi_img = out / "iso/efi.img"
    efi_img.parent.mkdir(parents=True, exist_ok=True)
    with efi_img.open("wb") as image:
        image.truncate(32 * 1024 * 1024)
    run("mkfs.fat", "-n", "VEYOS", str(efi_img))
    run("mmd", "-i", str(efi_img), "::/EFI", "::/EFI/BOOT", "::/drivers")
    run("mcopy", "-i", str(efi_img), str(efi_bin), "::/EFI/BOOT/BOOTX64.EFI")
    run("mcopy", "-i", str(efi_img), str(kernel_elf), "::/kernel.elf")
    run("mcopy", "-i", str(efi_img), str(driver), "::/drivers/demo.adrv")
    (iso_root / "EFI/BOOT/efi.img").write_bytes(efi_img.read_bytes())
    run(
        "xorriso", "-as", "mkisofs", "-iso-level", "3", "-full-iso9660-filenames",
        "-o", str(out / "veyos-uefi.iso"), "-e", "EFI/BOOT/efi.img",
        "-no-emul-boot", str(iso_root),
    )
    print(f"BIOS image: {bios} ({kernel_bin.stat().st_size} byte kernel)")
    print(f"UEFI ISO: {out / 'veyos-uefi.iso'}")


if __name__ == "__main__":
    main()

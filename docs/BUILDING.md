# Building VeyOS

## Supported development environment

The repository targets x86_64 and uses a nightly Rust toolchain for the custom kernel target and UEFI `build-std`. Build scripts use NASM, LLVM `objcopy`, FAT utilities, xorriso, Make, Python 3, and (for QEMU testing) QEMU x86_64 plus OVMF.

On Arch Linux, install the equivalents of: `base-devel`, `nasm`, `llvm`, `xorriso`, `mtools`, `dosfstools`, `qemu-system-x86`, `qemu-img`, and `edk2-ovmf`. Install rustup/nightly with the `rust-src` and `llvm-tools-preview` components. WSL users can use Ubuntu 24.04 or Arch Linux under WSL; QEMU TCG is the portable path. KVM is optional and only usable when `/dev/kvm` is actually accessible.

The Makefile prepends `$HOME/.cargo/bin` to `PATH` because system Cargo packages can be stable while the crates pin nightly.

## Builds

From the repository root:

```sh
make kernel      # kernel and BIOS raw-image payload
make all         # BIOS boot image at build/veyos.img
make uefi        # UEFI loader crate
make drivers     # demo .adrv payload
make iso         # UEFI ISO at build/veyos.iso
```

`make iso` builds kernel, UEFI loader and driver dependencies. The BIOS image is a custom raw boot image, not an installer. The UEFI ISO is an EFI-bootable image. Do not assume either image is suitable for physical installation.

## QEMU

```sh
make run
make run-uefi
```

The UEFI Make target expects OVMF at `/usr/share/edk2/x64/OVMF.4m.fd`; override the Make variable `OVMF` when needed. Interactive targets are for manual use; automated testing uses bounded headless QEMU sessions. No build command writes to physical media. `make flash` is deliberately excluded from CI and writes a selected device; do not point it at internal storage.

See [TESTING.md](TESTING.md) for smoke and full regression commands.

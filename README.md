# VeyOS

![Fast CI](https://github.com/skyteadev/VeyOS/actions/workflows/fast-ci.yml/badge.svg)
![Security](https://github.com/skyteadev/VeyOS/actions/workflows/security.yml/badge.svg)
![Latest development release](https://img.shields.io/github/v/release/skyteadev/VeyOS?include_prereleases&label=latest%20development%20release)
![License: AGPL-3.0-only](https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg)

**VeyOS is an experimental x86_64 operating system built from scratch with Rust and Assembly.** It is a learning and systems-engineering project, not a production operating system. Its kernel boots through BIOS and UEFI paths and contains early memory management, interrupt handling, a scheduler, a VFS/VDFS storage stack, a device API, a compatibility layer, a text console and experimental graphics/device drivers.

> **Experimental software:** do not use VeyOS to store important data or as a security boundary. Hardware support and reliability vary by path. QEMU tests do not establish bare-metal compatibility. In particular, QEMU USB enumeration does not prove reliable USB HID keyboard input on an HP 240 G8 or other physical machines. See [hardware compatibility](docs/HARDWARE_COMPATIBILITY.md).

## Project status

Current package metadata identifies the kernel as `0.1.0`. Development releases use VeyOS-<version>-<channel>-<build> identifiers and are published as GitHub pre-releases only after Full Regression, Fast CI, and Security succeed for the exact tested commit.

Implemented and tested in bounded configurations include BIOS stage-1/stage-2 loading, a separate UEFI loader, x86_64 kernel entry, PMM/VMM/heap, GDT/TSS/IDT and legacy interrupt support, BIOS/UEFI shell boots, VDFS v1/v2 with a bounded metadata journal, VCL's implemented native/Linux syscall subset, CPU bootstrap and kernel-worker scheduling experiments, GOP/VGA console fallback, and QEMU VirtIO-GPU 2D/MSI-X paths. These are project-specific implementations, not claims of general hardware or ABI compatibility.

The kernel can start and park APs, and has bounded kernel-worker scheduling experiments. **Userspace SMP and cross-CPU TLB shootdown are not implemented/verified.** VDFS flush and journal guarantees are limited to the documented device model and tested QEMU scenarios; power-loss durability on physical hardware is not established. USB HID bare-metal input is not verified. VCL is not POSIX-complete or generally Linux-compatible. VDG desktop/compositor is planned, not implemented.

See [the roadmap](docs/ROADMAP.md), [architecture](docs/ARCHITECTURE.md), [audit](VEYOS_AUDIT.md), and milestone reports for evidence and limitations. Results use **PASS**, **FAIL**, **SKIP**, and **NOT VERIFIED** distinctly.

## Architecture

| Component | Scope |
|---|---|
| **VeyKernel** | Freestanding Rust `no_std` x86_64 kernel, assembly entry/trampoline, memory, interrupts, scheduler, drivers and shell. |
| **VDFS** | VeyOS filesystem with legacy v1 handling and v2 metadata journaling/replay; no automatic repair and no broad power-loss guarantee. |
| **VDBA** | Device/driver API and device discovery/integration. Device coverage remains experimental. |
| **VCL** | VeyOS compatibility/process/syscall layer, with a tested subset and explicit ABI gaps. |
| **VDG** | Future native desktop/graphics layer. A framebuffer console and experimental 2D presentation exist; VDG desktop is not complete. |

Boot paths: BIOS uses the repository's custom two-stage loader and raw BIOS image; UEFI uses `uefi_loader/` and an EFI-bootable ISO. Detailed maps are in `docs/boot/`.

## Get a development build

Pre-releases are available from [GitHub Releases](https://github.com/skyteadev/VeyOS/releases). Downloaded images are for disposable virtual machines. Verify the release-ID-prefixed SHA256SUMS file attached to each release before use. Development images are not stable releases.

## Build and run

See [docs/BUILDING.md](docs/BUILDING.md) for Arch Linux/WSL dependencies and [docs/TESTING.md](docs/TESTING.md) for bounded QEMU tests. Typical commands:

```sh
make all                 # BIOS image: build/veyos.img
make iso                 # UEFI ISO: build/veyos.iso
make run                 # interactive BIOS QEMU
make run-uefi            # interactive UEFI QEMU (requires OVMF)
make m19.2-a1-full-host-tests
```

Do not use `make flash` unless deliberately installing to a disposable device; it writes to the selected block device. CI never runs that target.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md), [the Code of Conduct](CODE_OF_CONDUCT.md), and [the security policy](SECURITY.md). Start with a focused issue or pull request and include reproducible build/test output. No contribution is presumed available for proprietary relicensing beyond the license already granted for this repository.

## License

VeyOS is licensed under **GNU Affero General Public License v3.0 only (AGPL-3.0-only)**; see [LICENSE](LICENSE) and [licensing history](docs/LICENSING.md). Third-party components keep their own licenses and notices. Previously distributed MIT-licensed snapshots retain the MIT permissions granted with those copies; this change applies to the VeyOS source distributed from this commit onward. See [CONTRIBUTING.md](CONTRIBUTING.md) for the contributor licensing grant required for future submissions.

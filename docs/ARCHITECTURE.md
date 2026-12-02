# VeyOS architecture

## Boot and kernel

VeyOS has separate BIOS and UEFI boot paths. BIOS uses `bootloader/boot.asm`, `bootloader/stage2.asm`, `tools/package_bios.py`, and the kernel bootstrap trampoline. UEFI uses `uefi_loader/` to load the kernel ELF, acquire GOP and firmware memory-map data, and leave boot services. See `docs/boot/BIOS_LOADER_LAYOUT.md` and `docs/boot/UEFI_LOADER_LAYOUT.md`.

`kernel/` is a freestanding Rust `no_std` kernel. The top-level `main.rs` coordinates descriptor/interrupt setup, physical and virtual memory, allocation, hardware discovery, storage/filesystems, VCL and shell startup. Modules under `kernel/src/` implement x86_64 state, drivers, terminal/graphics, VFS/VDFS, VDBA and VCL. `userland/` builds small VeyOS ELF fixtures. `tools/` contains packagers and host-side integrity/loader tests.

## Subsystems

- **VeyKernel:** paging, PMM/heap, IDT/GDT/TSS, legacy PIC/APIC paths, scheduler, process/syscall support, shell.
- **VDFS/VFS:** block-device abstraction, AHCI backend, VDFS v1/v2 parsing and bounded v2 metadata journal. Recovery and flush semantics are in `docs/vdfs/JOURNAL_DESIGN.md`.
- **VDBA:** device/driver abstraction and experimental PCI, xHCI, keyboard, AHCI and VirtIO-GPU integration.
- **VCL:** native and partial Linux ABI dispatch, ELF loading, process lifecycle and file descriptions. It is not a POSIX or general Linux runtime.
- **Graphics:** software framebuffer console, GOP/VGA fallback and optional QEMU VirtIO-GPU 2D backend. This is not GPU-accelerated rendering.
- **SMP:** tested CPU discovery/AP bootstrap and kernel worker experiments are bounded. Userspace scheduling and general cross-CPU TLB shootdown are not verified.

## Evidence boundary

The authoritative status is the milestone documentation and current CI artifacts. Historical reports describe their recorded commits/configurations and should not be presented as newly executed results. Hardware support is device- and firmware-specific. See `VEYOS_AUDIT.md` for open findings.

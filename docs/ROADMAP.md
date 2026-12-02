# Roadmap

This roadmap separates implemented work from incomplete engineering goals. Milestone reports retain test scope and limitations.

## Recorded work

- BIOS/UEFI boot, kernel memory/interrupt foundation, interactive shell, VCL process/syscall subset, VDFS integrity and v2 metadata journal/replay experiments.
- Framebuffer console and software rendering; optional QEMU VirtIO-GPU 2D presentation and MSI-X completion path.
- ACPI CPU discovery, AP startup/parking, and bounded kernel-worker scheduling experiments.
- BIOS image capacity expansion and UEFI allocation changes, with QEMU-specific verification documented in M19.2-A.1.

## Current incomplete areas

- **G0.2.1:** USB-exclusive HID input and physical HP 240 G8 validation are not verified; current QEMU enumeration/smoke is not equivalent.
- **M19.2:** userspace SMP, remote TLB shootdown, and safe cross-CPU frame reclamation are not implemented/verified.
- **Storage:** physical-device ordering, power-loss behavior, broad filesystem fuzzing and untrusted-media resilience require further work.
- **Drivers:** xHCI and VirtIO-GPU are experimental; physical controller compatibility remains limited/unverified.
- **VDG:** desktop/compositor/windowing is not implemented.
- **Compatibility:** no general POSIX, glibc, Windows, WLink or WinL compatibility.

## Suggested next work

1. Complete USB HID end-to-end input with isolated QEMU USB event injection and then physical-device validation.
2. Continue SMP only after address-space active-CPU tracking, TLB shootdown acknowledgement and safe frame quarantine/reclamation are demonstrated.
3. Extend VDFS fault/recovery coverage against explicit hardware storage assumptions.
4. Improve driver portability, observability and test isolation before starting VDG desktop work.

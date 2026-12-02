# Hardware compatibility and validation

VeyOS is experimental. There is no general hardware compatibility list. Treat all results as configuration-specific.

| Environment/path | Evidence status |
|---|---|
| QEMU x86_64 BIOS/TCG | Bounded boot/shell and subsystem regression evidence exists in milestone artifacts; not physical-hardware evidence. |
| QEMU x86_64 UEFI/OVMF/TCG | Bounded boot/shell, GOP, CPU and selected driver evidence exists; not vendor-firmware compatibility proof. |
| QEMU KVM | Optional on hosts where `/dev/kvm` access is real; CI does not require it. |
| QEMU xHCI USB keyboard | Controller/device enumeration is tested. QMP `sendkey` may be delivered through PS/2; USB-only HID key input is **NOT VERIFIED**. |
| HP 240 G8 USB keyboard | **NOT VERIFIED.** No physical HP 240 G8 is attached to hosted CI. |
| VMware Workstation 26H1 UEFI | **NOT VERIFIED** unless a specific retained VMware boot log is supplied; QEMU/OVMF does not establish VMware behavior. |
| Physical SATA/NVMe, GPU, USB mouse | **NOT VERIFIED** in GitHub Actions. Never attach important or internal drives to diagnostic builds. |

## Manual HP 240 G8 procedure

Use only a test USB keyboard and preserve internal storage. Boot a freshly built UEFI ISO from Ventoy or a disposable external medium; do not write the BIOS image to internal storage. Capture the serial/debug output through an available debug adapter or console and note BIOS/UEFI version, xHCI PCI IDs, MaxPorts, port status, selected USB port, slot ID, completion code, keyboard report events, and shell command markers. Test connection before boot, hotplug, modifiers, arrows, PageUp/PageDown and fallback behavior. Record failures and logs before rebooting. Do not mark compatible until USB-originated key reports are distinguished from PS/2 input.

## Manual VMware procedure

Use an isolated VM with no physical disk passthrough, keep RAM unchanged from the reproduction, attach the UEFI ISO read-only, use a snapshot/throwaway virtual disk only if storage testing is required, and capture the loader's COM1 memory-map/allocation diagnostics plus QEMU/VMware version and VM configuration. See `docs/boot/UEFI_LOADER_LAYOUT.md` for the allocation failure details. A successful boot must reach `_start` and the shell; GOP initialization alone is insufficient.

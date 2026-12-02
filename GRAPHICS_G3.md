# VeyOS Graphics G3 — Interrupts, Reconfiguration & Recovery

Date: 2026-11-15
Branch: `feat/g3-gpu-reliability`
Status: **PARTIAL**

## Summary

This G3 increment hardens the existing manual display-mode switch. The driver now constructs a distinct resource and backing surface while the old resource remains attached, switches scanout and presents the replacement, then retires the previous resource. The old CPU/DMA backing remains owned until the console acknowledges the new surface generation. Resource IDs are not reused during the active GPU lifetime; exhaustion fails the reconfigure request.

A generation-tagged `CompletionLatch` was added and host-tested for completion-before-wait, lost/spurious notifications, timeout-boundary completion and stale generations after reset. It defines the ordering primitive needed by a future IRQ path. **It is not connected to an interrupt handler or the production queue path.** Production commands remain bounded polling.

G3 is PARTIAL: no MSI-X/MSI/INTx completion path is implemented, no scheduler wait/wake is done by GPU IRQ, and QEMU runtime mode-change injection was not verified. The supported display refresh remains an explicit `gfxrefresh` poll.

## Initial inspection

- The VirtIO-GPU driver uses modern PCI transport, a single split control queue, one in-flight request, two fixed descriptors, contiguous pinned `DmaBuffer`s, release/acquire fences and bounded used-ring polling.
- PCI enumeration parses MSI/MSI-X capability metadata, but there is no validated PCI interrupt-vector routing/configuration API. IDT vectors 0x20, 0x21, 0x2c and 0x40 are already assigned; generic fallback gates do not acknowledge VirtIO ISR or LAPIC EOI for a GPU.
- The queue command path has no interrupt waiter or scheduler wakeup. Adding an MSI bit without vector setup, device ISR acknowledgement, queue dispatch and safe EOI would be unsafe.
- Device configuration is read only on `gfxrefresh`; G2 did not claim automatic hotplug.
- Original reconfiguration destroyed the active resource before creating the replacement. That left no valid GPU resource if candidate creation/attachment failed.
- DMA uses contiguous physical frames, identity-mapped CPU pointers, and physical address passed to the device. x86 QEMU coherent DMA is assumed. No IOMMU, noncoherent cache maintenance, scatter/gather or DMA isolation exists.

## Changes

- `kernel/src/graphics/virtio/mod.rs`: per-resource ID; transactional replacement ordering; old resource cleanup after new scanout presentation; retain old backing for console surface-generation handoff.
- `kernel/src/graphics/virtio/transport.rs`: generation-tagged completion latch with atomic acquire/release ordering and race-focused tests.
- `graphics-g3-artifacts/`: copied bounded BIOS/UEFI smoke and 16-case regression runners, logs, QEMU states, disposable SATA sentinel image, screenshots and result files.
- `VEYOS_AUDIT.md`: current G3 status and unresolved interrupt/DMA constraints.

## State and ownership

```text
GPU: Uninitialized -> Initializing -> Ready -> Disabled | Quarantined
Mode switch: old resource/backing live -> candidate create/attach -> set scanout -> present
            -> detach/unref old resource -> console acknowledges generation -> free old backing
```

A failed command continues through the G2 reset/quarantine policy: buffers are reclaimable only after device reset acknowledgement. If reset cannot be proven, existing `ManuallyDrop` ownership intentionally leaks the DMA arenas. A failed candidate transition keeps the retired old frame pinned until reset/drop or successful console handoff. The latch rejects generation-mismatched notifications; production currently polls and does not call it.

No interrupt mode is selected. MSI-X, MSI and INTx are **not enabled**. Polling is the only production completion path and remains bounded. No interrupt-context allocation, blocking or wakeup occurs because no GPU interrupt handler is registered.

## Display reconfiguration

The only implemented path is device-config polling through `gfxrefresh`. It queries display info, validates the selected mode and size, allocates a candidate frame, creates/attaches a unique resource, switches scanout, presents a full frame and only then retires the previous GPU resource. The previous CPU-visible frame remains until the shell switches the console and calls `complete_surface_activation`.

No automatic configuration event or hotplug claim is made. QEMU exposes `xres` and `yres` at device creation; the installed QEMU device property listing did not establish a supported runtime mutation workflow. Runtime resize/recovery remains unverified.

## Verification evidence

Machine-readable test totals: **50 PASS, 0 FAIL, 9 SKIP**. The 50 PASS count comprises 28 host test cases, two build/package steps, four BIOS/UEFI display smoke cases, and 16 M12–M16 regression configurations.

See `graphics-g3-artifacts/results.json`, `acceptance.json`, `benchmarks.json`, and screenshots.

- `timeout 180 make all uefi drivers`: PASS (final build log).
- Host protocol/transport tests: 17/17 PASS, including the new latch cases.
- Raster tests: see `raster-tests.log`; ANSI tests: see `ansi-tests.log`.
- BIOS/UEFI × VirtIO-GPU/fallback QMP smoke: 4/4 PASS for shell prompt, help/echo/clear, `gfxrefresh`, `gfxbench`, reboot recovery and no panic. VirtIO mode reported `scanout=0 mode=1280x720 format=B8G8R8X8_UNORM queue=control/polling`.
- M12–M16 16-configuration suite: results are recorded in `regression-matrix.log` and `regression-matrix-raw.json`; includes BIOS/UEFI, SATA/no SATA, default/max CPU, reboot, external ELF/no-file. SATA uses only `graphics-g3-artifacts/disposable-sata.img`; hashes are recorded per configuration.
- IRQ-backed completion, lost physical IRQ, spurious hardware IRQ, runtime resize, hardware reset, device removal, IOMMU/noncoherent DMA and CPU utilization: SKIP/not supported or not safely injectable.

Screenshots are PPM files in `graphics-g3-artifacts/screenshots/`, with BIOS/UEFI GPU and fallback boot/shell/final/reboot captures. QMP serial logs and CPU register snapshots are saved per smoke configuration.

## DMA and hardware limitations

- CPU VA and device address are distinct API values (`virt_ptr()` and `phys_addr()`), but current identity mapping means they numerically correspond.
- Queue, command/response arena and resource backing are physically contiguous and remain pinned while device-visible.
- x86 QEMU coherent DMA is assumed. No IOMMU, DMA isolation, noncoherent cache maintenance, physical-device compatibility, or SG backing is claimed.
- QEMU reset/reboot reinitialization passes smoke. Unresponsive physical reset and hardware failure injection are not tested.

## Reproduction

From repository root:

```sh
timeout 180 make all uefi drivers
bash graphics-g3-artifacts/build-iso.sh
timeout 180 python3 graphics-g3-artifacts/smoke.py
rustc --edition=2021 --test kernel/src/graphics/virtio/protocol.rs -o /tmp/veyos-g3-protocol
timeout 20 /tmp/veyos-g3-protocol
rustc --edition=2021 --test kernel/src/graphics/raster.rs -o /tmp/veyos-g3-raster
timeout 20 /tmp/veyos-g3-raster
rustc --edition=2021 --test kernel/src/terminal/ansi.rs -o /tmp/veyos-g3-ansi
timeout 20 /tmp/veyos-g3-ansi
# The matrix runner preserves its own sentinel image; initial run creates it.
timeout 720 python3 graphics-g3-artifacts/verify-regression.py
```

`smoke.py` uses snapshot mode for the BIOS image and the G3 ISO for UEFI. Regression SATA tests use a byte-patterned disposable image and compare pre/post SHA-256. No physical storage or `make flash` was used.

## Remaining G3 work and risks

- Implement and QEMU-verify MSI-X or MSI, including dedicated IDT vector, LAPIC destination, correct VirtIO ISR/config acknowledgement, spurious handling, EOI and queue completion dispatch. Otherwise keep polling.
- Connect the generation latch to a lost-wakeup-safe scheduler waiter only after scheduler IRQ locking semantics are established.
- Add a QMP-backed or deterministic mock test for actual candidate resource creation failure and successful reconfiguration. Existing QEMU smoke issues `gfxrefresh` without an injected display event.
- Add reset-generation protection to the production queue if requests can ever be concurrent or interrupt-completed; current transport serializes one command synchronously and reset acknowledgement gates buffer reuse.
- Investigate VGA/GOP fallback behavior after a true runtime device disappearance.

Recommended next milestone: finish a narrow MSI-X/MSI control-queue IRQ path on one CPU with polling fallback and deterministic completion/reset race tests, then add reproducible config-change injection before broadening device support.

## G3.1 update (2026-11-15)

The earlier G3 status above describes the state before G3.1: its control queue used polling and lacked an IRQ handler. G3.1 supersedes that status for the tested modern QEMU VirtIO-GPU setup. PCI MSI-X now routes the control queue to IDT vector `0x41` on xAPIC CPU 0; the production handler validates and signals used-ring completions and wakes a scheduler waiter. BIOS and UEFI QEMU evidence, forced-poll fallback and post-QMP-reset recovery are documented in [GRAPHICS_G3_1.md](GRAPHICS_G3_1.md) and `graphics-g3.1-artifacts/`. This is not a claim of general MSI-X hardware support, SMP support, or safe handling of injected in-flight device failure.

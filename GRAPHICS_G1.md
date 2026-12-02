# VeyOS Graphics G1 — VirtIO-GPU 2D

Date: 2026-10-25
Branch: `feat/g1-virtio-gpu`

## Architecture

The G0.1 `RecoveryTty` and rasterizer remain the console-facing path. The renderer writes to a CPU-visible surface; a small presentation hook queues dirty rectangles and drains them after the console guard has released its lock and restored interrupt state. The backend submits TRANSFER_TO_HOST_2D followed by RESOURCE_FLUSH. It does not rasterize on the GPU.

Display selection is fail-soft: initialize GOP first when available, then activate VirtIO-GPU only after a full resource/scanout setup and initial frame transfer succeeds. If GPU setup fails, the caller retains GOP; BIOS without GOP retains VGA text. Serial diagnostics are independent. The console header reflects the selected display mode.

### Transport and resources

- PCI identity: modern VirtIO GPU `1af4:1050`; legacy transport is not assumed.
- PCI capability list is traversed and common-config/notify capabilities are validated against BARs before mapping. Memory decoding and bus mastering are enabled after mappings and DMA arenas are ready.
- Negotiated feature: `VIRTIO_F_VERSION_1` only. Unsupported feature requirements cause graceful fallback.
- Queue: split control queue 0, power-of-two size capped at 8, 4096-aligned used ring, two descriptors per command, bounded polling, no device interrupts.
- DMA: existing contiguous pinned PMM `DmaBuffer` arenas hold the queue and image backing. Device-visible objects remain owned by the active driver. On rollback, the backend resets the device before freeing buffers; if reset does not acknowledge, buffers are intentionally leaked rather than freed while DMA might continue. Platform assumptions are x86 coherent DMA, reachable 1 GiB physical aperture, no IOMMU translation, and a single BSP.
- Resource: one 2D resource, one scanout, B8G8R8X8_UNORM, selected from GET_DISPLAY_INFO (prefers 1280×720, otherwise largest enabled scanout), with a 64 MiB cap.
- Commands: GET_DISPLAY_INFO, RESOURCE_CREATE_2D, RESOURCE_ATTACH_BACKING, SET_SCANOUT, TRANSFER_TO_HOST_2D and RESOURCE_FLUSH. DETACH_BACKING and RESOURCE_UNREF are issued on partial-initialization rollback. Device response types, lengths, rectangles, lengths and arithmetic are checked.
- Presentation is serialized by an atomic queue ownership gate; contention requeues/falls back to a full-frame update. Device waits occur outside console locking and have a fixed polling bound.

### BIOS MMIO/NX correction

The first BIOS-with-GPU run exposed a real reserved-bit page fault at the first common-config write: BIOS entered with EFER.NXE clear, while the MMIO mapping contained NX. Kernel startup now enables EFER.NXE only when CPUID advertises NX, before VMM/device mappings; unsupported CPUs do not receive NX PTE bits. Subsequent BIOS and UEFI GPU boots and reboot recovery passed. The failed diagnostic is retained under `graphics-g1-artifacts/initial-matrix/`.

## Files changed

- `kernel/src/graphics/virtio/{mod.rs,protocol.rs}` — modern PCI transport, command queue, 2D resource and host-testable wire checks.
- `kernel/src/graphics/mod.rs` — presentation hook, dirty-rectangle queue and GOP copy fallback.
- `kernel/src/drivers/pci.rs` — VirtIO-GPU identity in PCI scan summary.
- `kernel/src/main.rs` — CPUID-gated NXE setup and display backend selection.
- `kernel/src/vga.rs` — VirtIO surface activation and mode-aware header, preserving G0.1 console API.
- `Makefile` — opt-in G1 QEMU targets; normal boot configuration is unchanged.
- `graphics-g1-artifacts/` — bounded smoke/regression harnesses, disposable SATA image, logs, state, screenshots and test output.
- `GRAPHICS_G0_1.md`, `VEYOS_AUDIT.md` — architecture cross-reference and audit status.

## Verification

All test execution below used the rebuilt kernel. BIOS test boots used `build/veyos.img` with QEMU snapshot mode. SATA tests used only `graphics-g1-artifacts/disposable-sata.img`; the sentinel hash was checked before/after. No physical storage or flash target was used.

| Test | Result | Evidence |
|---|---|---|
| `timeout 120 make all uefi drivers` | PASS | `graphics-g1-artifacts/final-build.log` |
| Isolated UEFI ISO build | PASS | `graphics-g1-artifacts/final-iso-build.log` (xorriso prints an existing large-ESP load-size warning; OVMF boots it) |
| Raster host tests | PASS 7/7 | `raster-tests.log` |
| ANSI host tests | PASS 4/4 | `ansi-tests.log` |
| VirtIO protocol/queue host tests | PASS 4/4 | `protocol-tests.log` |
| BIOS/UEFI × GPU/fallback, commands and QMP reset | PASS 4/4 | `final-smoke.log`, `*-state.json`, serial/debug logs |
| M12–M16 regression matrix | PASS 16/16 | `regression-matrix-final.log`, `regression-matrix-raw.json`, per-case state files; includes CPU profiles, SATA sentinel immutability, process/memory, fault, VCL and shell markers |

QEMU chose **1280×720**, scanout 0, B8G8R8X8_UNORM, control/polling on both BIOS and UEFI with `virtio-gpu-pci,disable-legacy=on,xres=1280,yres=720`. UEFI-without-GPU reported active GOP. BIOS-without-GPU used its VGA text fallback. All four smoke boots accepted `help`, `echo g1shell`, and `clear`; prompt recovery and GPU reinitialization were checked after `system_reset`. Captured QMP CPU-register output is recorded in each state JSON.

### Reproduction

Run from repository root:

```sh
timeout 120 make all uefi drivers
bash graphics-g1-artifacts/build-iso.sh
timeout 360 python3 graphics-g1-artifacts/smoke.py
# 16 configurations: BIOS/UEFI, SATA/no-SATA, default/max CPU,
# normal/reboot, fixture/no-fixture profiles.
timeout 600 python3 graphics-g1-artifacts/verify-regression.py
rustc --edition=2021 --test kernel/src/graphics/raster.rs -o /tmp/veyos-g1-raster && /tmp/veyos-g1-raster
rustc --edition=2021 --test kernel/src/terminal/ansi.rs -o /tmp/veyos-g1-ansi && /tmp/veyos-g1-ansi
rustc --edition=2021 --test kernel/src/graphics/virtio/protocol.rs -o /tmp/veyos-g1-protocol && /tmp/veyos-g1-protocol
```

The smoke harness starts bounded QEMU sessions and uses BIOS snapshot mode, the isolated ISO, and QMP commands for input, CPU state, reset and screenshots. The regression harness creates/writes only its own disposable SATA image if absent and verifies its sentinel hash.

### Measurements

The driver emits `[G1-METRIC]` raw guest TSC ticks for initialization, initial full-frame transfer+flush, and the mean of the first 32 dirty updates. Latest captured values are in `bios-virtio-state.json` and `uefi-virtio-state.json`; they vary with host scheduling and reboot, and no TSC frequency calibration was performed. Treat them as reproducible counters, not time or FPS. Each state includes two boot generations. No CPU utilization benchmark or repeatable host wall-clock latency benchmark was run. Overall executed evidence is 37 PASS, 0 FAIL; 8 explicitly documented SKIP items are in `results.json`. Acceptance status is `PASS_WITH_LIMITATIONS` (6 PASS, 0 FAIL, 2 SKIP).

Screenshots (1280×720) include [BIOS VirtIO shell](graphics-g1-artifacts/screenshots/bios-virtio-shell.png), [UEFI VirtIO shell](graphics-g1-artifacts/screenshots/uefi-virtio-shell.png), and GOP/VGA fallback and reboot captures in `graphics-g1-artifacts/screenshots/`.

## Limitations and remaining risks

- Only modern PCI `1af4:1050` + VERSION_1 and one QEMU-tested B8G8R8X8 scanout are supported. Legacy transport, alternate formats, multiple scanouts and config-change handling are not implemented.
- Queue completion uses bounded polling rather than interrupts. Timeout/reset/error injection, queue exhaustion, device disappearance, and repeated presentation after protocol errors were not exhaustively fault-injected.
- DMA assumes coherent x86 without IOMMU and contiguous frames within the backend's addressability limit. Noncontiguous scatter/gather, cache maintenance on noncoherent systems and SMP queue synchronization are not supported.
- The resource remains resident for kernel lifetime. Partial initialization performs reset/detach/unref cleanup, but no ordinary OS shutdown path exists to verify graceful device teardown.
- The fallback tests cover absent GPU; a malformed capability/unsupported-device QEMU fixture was not available, so those paths are covered by checks in code but not runtime hardware tests.
- OVMF exposed only 1280×720. Mode-selection edge cases and varied pitch/pixel packing are host-tested at the renderer/protocol level, not via alternate VirtIO-GPU devices.
- This backend is not GPU acceleration. VeyOS security limitations documented in the audit remain; G1 does not claim secure userspace or production stability.

## Recommended G2 scope

Add VirtIO-GPU configuration-change handling and error/timeout recovery tests, enable interrupts only after verified routing, add bounded multi-rectangle coalescing benchmarks, and introduce a host-side mock transport for command/queue failure injection. Keep a compositor, 3D APIs and hardware-specific GPUs out of that driver hardening step.

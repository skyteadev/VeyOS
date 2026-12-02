# VeyOS Graphics G2 — VirtIO-GPU Hardening

Date: 2026-11-15
Branch: `feat/g2-gpu-hardening`

## Summary

G2 adds a transport-independent command layer and deterministic host mock to the modern VirtIO-GPU 2D driver. Device commands have bounded polling and strict response validation. Timeout, stale/malformed completion, and device-failure paths reset the device; the queue and DMA remain quarantined unless reset acknowledgement proves quiescence. Protocol failures disable the backend and the console can switch to GOP or BIOS VGA. The default boot path remains unchanged and does not require VirtIO-GPU.

The display config capability is polled only on the explicit `gfxrefresh` shell command. A valid changed mode gets a new pinned surface; the old surface stays owned until the console confirms its switch. Invalid/disabled scanouts fail over. Automatic hotplug is not claimed.

Dirty rectangles are clipped, coalesced, and promoted to a full-frame update when the union covers at least 75% of the surface. `gfxbench` runs bounded full-frame, small-region, and command samples after timer initialization and converts TSC ticks using the calibrated TSC frequency.

## Initial G1 audit findings

The G1 baseline had one split control queue and a fixed request/response descriptor pair with bounded polling, but it lacked a mockable transport boundary and deterministic completion/reset tests. A timeout left queue ownership uncertain; callers had no channel quarantine state preventing accidental reuse. The active driver also had no device-config event polling or surface-generation handoff, so display mode changes were not handled. Dirty rectangles collapsed to one bounding rectangle without a policy for excessive bounding area. Timing was logged as raw TSC cycles and was not converted to time. The G1 report records eight SKIP categories, including legacy transport, alternate modes/formats, IRQ completion, injected fault/queue exhaustion, noncoherent/IOMMU DMA, orderly teardown, calibrated timing and physical deployment. G2 preserves unsupported categories as limitations instead of implying coverage.

## Driver state and ownership

```text
Uninitialized -> Ready -> Disabled (reset acknowledged)
                     \-> Quarantined (reset not acknowledged)
```

- `Ready`: one serialized split control queue request at a time. Descriptor 0 is request, descriptor 1 is writable response; release/acquire fences surround publication and completion.
- `Disabled`: no further command reuse. Resources can be reclaimed after a successful reset acknowledgement.
- `Quarantined`: device ownership is uncertain. Device-visible queue and surfaces are intentionally leaked rather than returned to PMM.
- Queue, request/response arena, and framebuffer are contiguous pinned `DmaBuffer`s. On x86 QEMU the driver assumes coherent DMA. It does not support IOMMU translation, noncoherent cache maintenance, scatter/gather, or SMP queue access.
- A resize allocates the replacement frame first, detaches/unrefs the old resource, then retains the old allocation in `retired_frame` until `complete_surface_activation` confirms the console points to the new surface. Any failed handoff keeps memory pinned.
- Normal shutdown teardown is unavailable because the kernel has no display-device shutdown path; reset/drop cleanup is unit/logic reviewed but not exercised by an orderly guest shutdown.

## Fault behavior and configuration changes

`ControlTransport` separates low-level command submission/reset from `checked_command` protocol validation. The mock can complete, delay, drop, report queue full, return stale/malformed completion, or fail the device; reset can acknowledge or time out. Queue-full means no DMA ownership was acquired. Other uncertain outcomes are reset before the channel transitions to Disabled; an unacknowledged reset transitions to Quarantined and prevents further submissions.

The device config capability (`events_read`, `events_clear`, `num_scanouts`) is validated and manually polled. G2 supports a single validated enabled scanout and 64 MiB maximum surface. No display event returns without queue traffic. A display event re-queries display info; malformed, disabled, or out-of-count scanouts select fallback. Successful reconfiguration invalidates the surface generation and clears/redraws the console after handoff. QEMU hotplug/mode-change injection was not available in this environment, so actual reconfiguration is SKIP; classification and bounds are host-tested.

Console output still draws in software into CPU-addressable memory. GPU calls happen after the console state lock is released. Serial logging remains independent. On a runtime presentation fault, the backend requests fallback through an atomic flag; the shell loop switches to the saved GOP surface or BIOS VGA outside GPU/console locks. `gfxrefresh` also falls back when it finds a disabled backend. This is not GPU raster acceleration.

## Files changed

- `kernel/src/graphics/virtio/transport.rs` — bounded transport contract, reset/quarantine state machine, deterministic fault mock.
- `kernel/src/graphics/virtio/protocol.rs` — response/mode classification and dirty-region merge helpers/tests.
- `kernel/src/graphics/virtio/mod.rs` — device-config polling, safe surface handoff, reset-aware DMA cleanup, benchmarks.
- `kernel/src/graphics/mod.rs` — clipping and bounded dirty-region coalescing.
- `kernel/src/vga.rs` — preserve original GOP fallback independently of active GPU surface; safe console fallback/handoff.
- `kernel/src/shell.rs` — explicit `gfxrefresh` and `gfxbench` commands.
- `graphics-g2-artifacts/` — bounded build/smoke/regression tooling, QEMU logs, CPU state, screenshots, result JSON, and disposable SATA sentinel image.
- `VEYOS_AUDIT.md` — current G2 status and limitations.

## Verification

Commands are run from the repository root. All QEMU sessions have bounded timeouts. BIOS OS disk uses snapshot mode; regression storage uses only `graphics-g2-artifacts/disposable-sata.img`. No physical disk, `make flash`, or unrelated image was used.

| Test | Result | Evidence |
|---|---|---|
| Baseline `make all uefi drivers` | PASS | `graphics-g2-artifacts/baseline-build.log` |
| Final `make all uefi drivers` | PASS | `graphics-g2-artifacts/final-build3.log` |
| Protocol/transport host tests | PASS 14/14 | `graphics-g2-artifacts/protocol-tests.log` |
| BIOS/UEFI × VirtIO/fallback shell, refresh, benchmark, reboot | PASS 4/4 | `graphics-g2-artifacts/smoke-final.log`, per-case state and serial logs |
| M12–M16 regression matrix | See `results.json` | `graphics-g2-artifacts/regression-matrix.log`, raw JSON and per-case state |
| Runtime GPU mode change/hotplug | SKIP | QEMU harness does not inject the config event/mode mutation; classifier is host-tested |
| Non-acknowledging physical device reset / DMA behavior | SKIP | Host mock covers reset-timeout ownership quarantine; physical device fault injection is not safe/available |
| IOMMU and noncoherent DMA | SKIP | Unsupported platform path; x86 coherent assumption only |
| CPU utilization / console-scroll timing | SKIP | No calibrated CPU accounting benchmark; benchmark reports measured GPU command/presentation latency only |

The smoke configuration is modern `virtio-gpu-pci,disable-legacy=on,xres=1280,yres=720`, 128 MiB RAM, one vCPU. QEMU reported scanout 0, 1280×720, B8G8R8X8_UNORM, control queue size 8, polling. Captured BIOS/UEFI GPU and fallback screenshots are 1280×720.

Machine-readable totals: **47 PASS, 0 FAIL, 5 SKIP**. PASS counts include 25 host unit cases, one BIOS/UEFI build group, one ISO build, four smoke configurations and 16 regressions. The five skips cover runtime hotplug/mode mutation, hardware reset-timeout injection, GPU allocation-failure injection, IOMMU/noncoherent DMA, and CPU/console-scroll timing.

Observed `gfxbench` samples from this QEMU host (single run, no FPS claim):

| Firmware | Calibrated TSC | Init estimate | Full frame mean (3) | 32×32 mean (32) | GET_DISPLAY_INFO mean (32) |
|---|---:|---:|---:|---:|---:|
| BIOS | 1.178 GHz | 13,657 µs | 379 µs | 25 µs | 17 µs |
| UEFI | 1.176 GHz | 12,307 µs | 445 µs | 25 µs | 13 µs |

These are guest-side QEMU measurements and vary with host scheduling. They are not CPU utilization or physical GPU performance. See `benchmarks.json` for evidence and conditions.

## Reproduction

```sh
timeout 180 make all uefi drivers
rustc --edition=2021 --test kernel/src/graphics/virtio/protocol.rs -o /tmp/veyos-g2-protocol
/tmp/veyos-g2-protocol
bash graphics-g2-artifacts/build-iso.sh
timeout 300 python3 graphics-g2-artifacts/smoke.py
timeout 700 python3 graphics-g2-artifacts/verify-regression.py
```

For interactive manual testing, boot a G2 smoke configuration and run `gfxrefresh` to poll config events once; run `gfxbench` after timer initialization. The screenshot/log files are produced in `graphics-g2-artifacts/`.

## Remaining risks and G3

No automatic hotplug, config-change IRQ, physical device disappearance, true allocation-failure injection, or reset-timeout hardware test is claimed. A reset that does not acknowledge intentionally leaks pinned pages. Queue ownership is single-core and polling-only. QEMU exercises only modern x86 coherent DMA with B8G8R8X8 and one scanout. The driver cannot reclaim GPU resources during orderly OS shutdown because no shutdown path is present. Existing userspace security limitations in the audit are unchanged.

Recommended G3: add interrupt-backed config/completion only after IRQ ownership is verified; use an abstract DMA allocator with explicit pin/mapping lifetime; run repeated init/failure/teardown tests against a richer fake device; add QEMU display hotplug/mode-change coverage and multi-rectangle batching. Keep acceleration/compositor work separate.

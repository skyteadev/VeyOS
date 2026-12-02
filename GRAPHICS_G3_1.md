# VeyOS Graphics G3.1 — Hardware IRQ Completion

**Status: PASS for the tested QEMU xAPIC/MSI-X configuration; hardware coverage remains limited.**

## Summary

G3.1 adds a production MSI-X path for the modern VirtIO-GPU control queue. The device is discovered through PCI capability data, its MSI-X table is mapped and bounds-checked, queue vector 0 is selected, and an unused IDT vector (`0x41`) is directed to the boot CPU's local APIC ID. The MSI-X table entry is masked while the ISR and queue state are published, then unmasked only after the vector is ready. PCI INTx is disabled for this function. Failures retain bounded polling.

The GPU driver remains independent of the console API. Existing GOP and BIOS VGA fallback paths remain available. G3 runtime display resizing remains manual and outside this increment.

## IRQ and scheduler path

A queue command is submitted with interrupts disabled while the generation-tagged waiter is published. The device is notified only after the latch and waiter TID are visible. If the guest had interrupts enabled and VCL is initialized, the submitting thread sleeps through the scheduler with a bounded timeout. The vector `0x41` handler reads the VirtIO ISR status (acknowledging it), checks the used-ring index moved by exactly one, validates the expected head and response length, signals the matching generation, and calls `wake_thread`. That API reports whether a blocked thread was changed to Ready; the diagnostic `scheduler_wakeups` counter increments only on that transition. The shell's later `waiter_resumed` counter is incremented after the command caller continues.

The interrupt path then reads the completed used index once; it does not poll the used ring to service that completion. If there is no usable IRQ context, the waiter times out, or the latch is not signaled, a bounded polling path remains. A timeout does not release device-visible DMA buffers unless device reset has established quiescence.

## PCI / routing evidence

QEMU `info pci` reports VirtIO GPU `1af4:1050`, MSI-X capability at `0x98`, and table size 3. On this single-vCPU QEMU profile the selected route is MSI-X vector `0x41`, destination APIC ID 0, control queue vector 0. BIOS and UEFI logs both show the route being configured and reconfigured after QMP `system_reset`.

The implementation uses xAPIC MSI destination encoding for the current one-CPU setup. It does not provide general vector allocation, x2APIC routing, MSI fallback, INTx fallback, or SMP routing. The device's configuration interrupt is counted if seen, but automatic hotplug/display-mode events are not subscribed or claimed.

## State and diagnostics

`gfxirq` reports actual IRQ, queue/config interrupt, completion, scheduler wake, waiter resume, used-ring, polling, spurious, timeout, reset and stale-generation counts. `gfxirq poll` masks MSI-X and selects polling; `gfxirq on` attempts to restore MSI-X. `gfxbench` records calibrated-TSC means and observed min/max values.

In the recorded BIOS and UEFI runs the production handler received 1,482 queue interrupts, validated 1,482 used-ring completions, enqueued 1,482 scheduler wakeups, and resumed 1,482 waiters. Twenty-four boot-time requests completed by polling before normal interrupt-backed waiting was available. After explicit `gfxirq poll`, poll-completion counts advanced as expected. See `graphics-g3.1-artifacts/irq-evidence.json` for exact values and raw log references.

## Build and verification

Executed successfully:

```sh
rustfmt --check kernel/src/graphics/virtio/mod.rs kernel/src/graphics/virtio/transport.rs kernel/src/vdba/interrupts/idt.rs kernel/src/vdba/pci.rs kernel/src/main.rs kernel/src/shell.rs kernel/src/vcl/scheduler.rs
timeout 180 make all uefi drivers
rustc --edition=2021 --test kernel/src/graphics/virtio/protocol.rs -o graphics-g3.1-artifacts/protocol-tests
timeout 30 graphics-g3.1-artifacts/protocol-tests
timeout 300 make g31-qemu-test
timeout 300 python3 graphics-g3.1-artifacts/verify-regression.py
```

`cargo test --target x86_64-veyos.json` was attempted but is **SKIP** for useful target tests: Cargo built `font8x8` against a second `core`, failing with duplicate `sized` lang item. Host `rustc --test` tests were used instead (20 protocol/transport tests; 7 raster tests and 4 ANSI tests were already compiled/run and retained in the artifacts).

The smoke matrix exercised BIOS fallback, BIOS VirtIO GPU, UEFI GOP fallback and UEFI VirtIO GPU. It ran `help`, `echo`, `clear`, `gfxrefresh`, `gfxirq`, `gfxbench`, forced polling and another benchmark, then issued QMP `system_reset`. The updated runner waits for new post-reset markers rather than accepting old shell output. It saved serial logs, QMP PCI/CPU state, and boot/shell/final/reboot PPM screenshots under `graphics-g3.1-artifacts/`.

The M12–M16 16-configuration matrix passed for BIOS/UEFI, CPU profiles, SATA/no-SATA, native/compat external fixture, and missing fixture. SATA used only `graphics-g3.1-artifacts/disposable-sata.img`; its sentinel hash was unchanged in all 16 runs.

## Performance observation

The single-session QEMU measurements are in `graphics-g3.1-artifacts/benchmarks.json`. TSC was calibrated against HPET (~1.185 GHz). Each run used 3 full-frame samples, 32 small-region samples and 32 command samples. IRQ completion is slower than polling in these observations because a command incurs scheduler block/wake transitions. These samples do not establish a general performance result or CPU utilization.

## Fault handling and limits

Host transport tests cover generation latch races, completion-before-wait, duplicate/stale notifications, cancellation at timeout, used-ring validation, timeout quarantine and reset-before-reclaim. Actual QEMU lost-interrupt, IRQ-during-device-reset, in-flight DMA timeout, queue exhaustion and malformed-device-response injection were not executed; they are explicitly SKIP. QMP reset/reboot was tested at system level, not as a GPU reset injected while a request was in flight.

DMA memory is contiguous and identity-mapped in the current x86 setup. The implementation assumes coherent DMA and has no IOMMU, non-coherent cache maintenance, scatter/gather backing, or general DMA isolation. The MSI-X BAR mapping and table index are validated against parsed BAR/capability bounds, but broad physical-device compatibility is unverified.

## Reproduction and evidence

- `make g31-qemu-test` rebuilds and runs the four firmware/backend smoke cases.
- `timeout 300 python3 graphics-g3.1-artifacts/verify-regression.py` runs the 16-case regression matrix using the disposable SATA image.
- `graphics-g3.1-artifacts/results.json`, `acceptance.json`, `irq-evidence.json`, and `benchmarks.json` contain structured outcomes.
- `graphics-g3.1-artifacts/screenshots/` contains 16 QEMU screenshots (boot, shell, final, reboot for each smoke case).
- Full serial logs, state dumps, QMP `info pci` / `info registers`, build logs and test logs are preserved in the same directory.

## Recommended next milestone

G3.2 should add controlled, deterministic IRQ/device fault injection and verify timeout/reset while a request owns DMA. It should also test interrupt masking and queue recovery under command concurrency, then extend MSI-X routing beyond the current one-vCPU xAPIC QEMU profile. Keep polling as the fallback until those ownership transitions are exercised.

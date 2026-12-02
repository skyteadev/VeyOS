# VeyOS M19.1 — SMP kernel-worker scheduler

## Result

**PARTIAL, with verified multicore kernel-worker scheduling in QEMU TCG.** BIOS and UEFI boot on 1/2/4 vCPUs; the bounded worker suite executed on multiple CPUs, measured overlapping worker intervals, validated pinned ownership, atomic and locked counters, timer-driven preemption, block/wakeup, queue-full recovery, task completion and cleanup. This does not make general VeyOS services SMP-safe.

## Design and changes

M19.1 adds a separate pinned kernel-worker scheduler in `kernel/src/smp/scheduler/`. Each CPU has its own fixed-capacity (16 item) FIFO, lock, current-task identity, borrowed/idle stack context, task retirement list and atomic counters. Tasks have immutable CPU ownership and explicit prepared/runnable/running/blocked/exiting states. Context switching uses a cooperative x86_64 ABI preserving RBX, RBP, R12–R15. Queue locks disable local interrupts and use acquire/release atomics; they are dropped before blocking/context switch. Wakeup publishes runnable state before a bounded reschedule IPI. APs use local APIC timer vector `0x42` and reschedule vector `0x43`; handler wrappers save GPRs and acknowledge the local APIC before scheduling work. APs begin in a local `sti; hlt` idle path. A `fw_cfg` option `opt/veyos/smp-mode=off` parks APs with interrupts masked. CPU0's existing VCL scheduler is not replaced: the new BSP worker scheduler is activated only by the explicit `smptest` shell command, and its timer is restored to the VCL vector `0x40` afterward.

The shell adds `schedstat` and `smptest`; existing `cpuinfo` remains. Queue-unit tests and host tests for ACPI MADT/RSDP/startup layout are run by the M19.1 host target. The build target packages only into M19.1-specific images. `--gc-sections` and one codegen unit keep the flat BIOS kernel at 587,616 bytes, within the existing 589,824-byte load cap.

## Worker test coverage and evidence

The shell `smptest` creates deterministic pinned tasks and then waits with interrupts enabled. The tests cover independent CPU-bound work, per-task start count (no duplicate run), CPU-affinity checking, shared atomics, an IRQ-safe spinlock-protected counter, cooperative yields, timer preemption, a blocked task woken from another CPU with an IPI, simultaneous cross-CPU execution intervals, a full queue rejection, completion and stack reclamation. The observed counts are recorded in `graphics`-independent serial logs under `milestone19.1-artifacts/serial/` and summarized in `parallelism-evidence.json`.

Representative 4-vCPU BIOS run: `workers=22 reaped=22 overlaps=91 atomic=64460 wake=yes locked=704`; post-run counters showed timer preemptions on CPU0 and each AP and received reschedule IPIs. BIOS/UEFI 2-vCPU runs each reported nonzero overlaps and wakeup success. These are QEMU TCG demonstrations, not performance claims. TSC overlap validation relies on the synchronized virtual TSC behavior of the tested QEMU configuration; it is not a portable cross-machine clock guarantee.

## QEMU matrix

`milestone19.1-artifacts/regression-matrix.json` records 12/12 PASS cases: BIOS and UEFI with 1, 2 and 4 vCPUs; 2-vCPU forced-scheduler-off; 2-vCPU VirtIO-GPU-present; and 2-vCPU SATA sentinel cases. The 2-vCPU reset/reboot cases passed. SATA image SHA-256 remained `df152543e3580a7b6bd8dd00193a3d21f5db0a1796fb2b5110ed4ad506d2c714` before/after in both firmware paths. QEMU used TCG, 128 MiB, disposable M19.1 media, and bounded runner timeouts. Exact per-case argument arrays are in the matrix JSON.

The M18 abrupt-stop journal replay was explicitly rerun using private copies of the existing diagnostic BIOS/UEFI media. QEMU was killed after the durable commit flush but before home writes; UEFI recovery replayed the journal, and the host checker reported clean metadata and exact probe contents/hash. Original media hashes matched their private copies before/after. Evidence: `milestone19.1-artifacts/m18-crash/abrupt-replay-m191-20261117-062056.json`.

## Build and regression status

- `make m19.1-qemu-test`: PASS; builds private BIOS/UEFI M19.1 media, runs host tests and bounded QEMU matrix. Final summary: 12 PASS, 0 FAIL, 0 SKIP.
- Host queue tests: 3/3 PASS. ACPI/startup host tests: 9/9 PASS. Existing M18 VDFS host tests/checker and seeded-image checks: PASS (details/logs in artifacts).
- M18 abrupt-stop replay: PASS as described above.
- Kernel/UEFI `cargo fmt --check`: FAIL due existing repository formatting differences (including `kernel/build.rs`, `kernel/src/block.rs`, `uefi_loader/src/main.rs`). Captured in `cargo-fmt-*.log`; no repository-wide formatting was applied.
- An M18 diagnostic-feature rebuild was attempted and its flat binary exceeded the BIOS loader cap (594,464 bytes vs 589,824); packaging stopped before media was modified. This is separate from the passing M18 replay using pre-existing diagnostic media and is recorded as a build limitation.
- The complete historical 16-configuration M12–M16 suite, all M17 fault injection, and the full M18 suite were not rerun. They are SKIP, not PASS. The M19.1 QEMU boot path does exercise existing M12–M15 self-tests visible in serial logs, but that is not a substitute for the full matrices.

## Isolation and limitations

- User processes, VCL, shell, VFS/VDFS journal mutation, AHCI, allocator users outside this narrow test scheduler, page-table mutation, and VirtIO-GPU command submission remain BSP-only. Kernel test workers must not invoke these services.
- No user process runs on APs. There is no migration, load balancing, general task API, cross-CPU TLB shootdown, or shared address-space mutation support.
- The worker scheduler's BSP activation is test-command scoped. APs are in interruptible local idle and receive local timer/IPI interrupts, but do not run general services.
- Existing global allocator/PMM and subsystem locks have not been converted into a general SMP-safe kernel foundation. IRQ-safe scheduling locks protect only this scheduler.
- FPU/SSE state is not context-switched for these kernel workers; the workload and target policy avoid SIMD. FS/GS bases are not repurposed. General AP exception recovery remains limited.
- xAPIC is used; no x2APIC scheduling path. QEMU TCG is the only verified runtime environment. No claim of production SMP safety is made.

## Reproduction

From repository root (QEMU, OVMF, Rust nightly/build-std, NASM, `objcopy`, FAT/ISO utilities installed):

```sh
make m19.1-qemu-test
```

This has a 900-second QEMU matrix timeout. To rebuild only private media:

```sh
make m19.1-build
```

The runner's exact QEMU command lines, output paths, QMP CPU states, serial logs, scheduler diagnostics and SATA hashes are retained in `milestone19.1-artifacts/regression-matrix.json` and `milestone19.1-artifacts/serial/`. M18 replay reproduction:

```sh
python3 milestone19.1-artifacts/run_m18_crash_replay.py
```

This copies the pre-existing M18 diagnostic media into M19.1's private artifact directory and only writes disposable images there.

## M19.2 recommendation

Add a production-safe kernel worker API with admission/affinity controls; make allocator/PMM and logging concurrency contracts explicit; add true per-CPU idle/current state ownership instead of relying on the AP bootstrap stack; then test blocked-task races and interrupt nesting under a dedicated deterministic harness. Keep userspace BSP-only until address-space ownership, TLB shootdown, TLS/FPU state and process-table synchronization are separately verified.

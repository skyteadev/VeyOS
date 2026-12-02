# Milestone 14: runtime hardening and reliability

Date: 2026-10-08. Scope: current working tree, BSP x86_64. Reviewed AGENTS.md, the audit, M12/M13 reports and latest matrix/security evidence. Existing workspace changes and historical artifacts were preserved. No physical disks, flash, destructive cleanup or external untrusted binaries were used.

## Implementation

### CPU state and TLS

`kernel/src/vcl/arch/x86_64/runtime.rs:4` adds a 16-byte-aligned, inline per-thread FXSAVE64 image plus FS/GS bases. New threads start with empty x87 tags, control word 0x037f, MXCSR 0x1f80, zero XMM registers and zero TLS bases. CPUID requires x87, FXSR, SSE and SSE2. CR0.MP/NE are set and EM/TS cleared; CR4.OSFXSR/OSXMMEXCPT are set. OSXSAVE and FSGSBASE remain disabled: AVX/YMM/AVX-512 and direct FS/GS-base instructions are deliberately unsupported.

Both cooperative and timer-frame switches save the outgoing image/MSRs and restore the incoming state while IF is masked, before scheduler identity/context handoff (`scheduler.rs:274`, `:354`). Dead-state storage remains live until M12's off-stack reaper. The GPR switching ABI and CpuContext assembly offsets are unchanged. All 16 XMM registers, x87/MMX register storage and MXCSR are preserved by FXSAVE64/FXRSTOR64; no lazy TS ownership protocol is used.

The kernel target remains soft-float, emits no SIMD register operands and uses no FS/GS-relative TLS. Consequently ordinary IRQ/exception/syscall kernel code does not clobber incoming extended state or depend on user TLS bases; saving on a real scheduling switch is sufficient. **This invariant must be revisited before adding SIMD or compiler TLS to the kernel.** It is not a universal kernel SIMD entry protocol. arch_prctl still rejects bases outside the dedicated canonical user region, except zero. Hardware bases are authoritative and sampled at each switch. No automatic ELF PT_TLS setup or libc TLS ABI is supplied.

A latent CPUID helper bug was exposed by size optimization: its unconstrained EBX output could alias RBX, then POP RBX overwrote the result. CPU max consequently lost SMEP/SMAP detection. The helper now uses the core CPUID intrinsic, also used by the timer subsystem. Runtime detection and RDRAND detection use the same helper. The failed matrix and disassembly are retained as `pre-cpuid-*`; acceptance uses the corrected build. The misleading VGA AVX-enabled label was corrected.

### Allocator

`kernel/src/heap.rs:135` aligns the actual payload with checked arithmetic and splits a free prefix when necessary. Headers remain immediately before payloads and 16-byte aligned. Tiny unusable prefixes are advanced to the next aligned payload. Suffix splitting retains minimum block sizes. Deallocation (`:239`, approximately) sweeps adjacent free blocks, including predecessors, so freeing in arbitrary order coalesces correctly.

Heap mutation remains under the IRQ-masking lock. Allocation/deallocation perform no allocations or logging while holding it. Oversized layouts return null. Bootstrap heap reservation failure now fails explicitly rather than returning from init and allowing a false ready status. Infallible allocations elsewhere still invoke the fatal allocation-error handler; this milestone does not make every kernel path fallible.

Tests cover alignment 8/16/32/64/256/4096, fragmented mixed layouts, data retention, shuffled frees, full-heap reuse/exhaustion, oversized requests, alloc_zeroed and realloc preservation with 4096 alignment. Exact used/free accounting returns to its baseline.

### OOM and lifecycle

PMM and heap have crate-private deterministic RAII failure injection scoped to the allocating BSP TID. Other runnable children are not subjected to the parent's failpoint. Hooks are disabled outside each test scope and cannot be activated by a syscall.

`memory/address_space.rs:163`, `:283` prune partially created empty table paths on failure as well as on successful unmap, without interpreting huge/foreign entries as owned pointers. Anonymous map rollback is tested across a 2 MiB PT boundary while the address space remains alive. This closes M13's bounded-empty-table retention case.

`exec.rs:36` prepares fallible image/stack resources before publishing a runnable child. Thread-allocation and PCB-binding errors terminate/reap unpublished resources and propagate failure. Fixed PCB/TCB tables are exhausted in tests; no leaked process slot, stack, frame or heap allocation remains.

`exec.rs:105` replaces a 64 KiB automatic VFS image buffer with a fallible heap buffer: syscall kernel stacks are only 16 KiB. VFS handles close on both read/allocation success and failure. A separate 16 KiB kernel-thread test loads `/dev/zero`, rejects its invalid ELF, injects buffer OOM and checks reclamation. `memory/stack.rs:134` preflights argument count and complete initial-stack size before any physical alias write; overlong arguments fail rather than crossing the top page.

### Syscalls and interrupt safety

The syscall trampoline saves registers and installs the kernel stack before Rust enables IF. Kernel syscall work can now be timer-preempted. CLI immediately after the Rust call keeps final POP RSP/SYSRET atomic. Existing IRQ-safe locks still mask IF around critical sections.

nanosleep uses the scheduler's sleeping-thread mechanism with checked conversion to configured tick frequency, a conservative extra tick, and a 60-second request limit. Invalid remainder output is checked before blocking. Linux syscall 35 is mapped correctly; syscall 230 previously used the wrong argument signature and now returns ENOSYS until clock_nanosleep is implemented. Monotonic clock_gettime uses the selected calibrated VDBA clocksource. Realtime, CPU clocks and gettimeofday return ENOSYS rather than fabricate clock semantics.

fork/clone/exec/wait/futex/robust-list/prlimit/socket operations return ENOSYS before pointer construction. Unknown syscalls also return ENOSYS. Existing real yield/read/write/memory operations remain; copy sizes and mapping quotas bound their work. Console reads are nonblocking; full POSIX blocking stdin is not implemented. open validates supported flags, openat rejects unsupported directory FDs, and failed FD allocation closes any acquired VFS handle. VFS dup is rejected until shared-description reference counting exists; console/special-device duplication remains usable.

Enabling syscall preemption required addressing reachable storage lock defects. `vfs/mod.rs:27` serializes the entire mutable SATA/VDFS borrow (mount, callback and sync). All handle-table locks now use RAII so an invalid-handle `?` cannot leave the lock held. Repeated invalid read/write/seek/fstat/truncate followed by lock reacquisition is tested. AHCI command completion uses a finite 500000-iteration poll. This is not a complete storage concurrency, latency or malformed-metadata solution; long IRQ-masked transactions remain a limitation.

The release profile uses opt-level `s` with existing LTO to fit runtime diagnostics in the fixed BIOS budget. The first opt-level 2 runtime build exceeded that budget and was rejected by Makefile; the loader was not enlarged or rewritten.

## Verification and acceptance

Final machine-readable results: `milestone14-artifacts/results.json` and `runtime-results.json`. The latter checks actual exception vectors/error codes, register bits, baseline/final accounting, injected-failure coverage, positive timer-frame switch counts, disk hashes and matching ISO/kernel ELF, in addition to in-kernel assertions and boot markers.

| Check | Verified PASS evidence |
| --- | --- |
| BIOS/UEFI, no SATA/SATA, default/max CPU and repeated SATA boots | Ten configurations; original M12/M13 booleans plus new runtime booleans |
| Initial/per-thread x87/MXCSR/XMM/TLS | Three Ring 3 fixtures per boot; two concurrent children with different PID-derived patterns |
| Preemption and syscalls | Eight rounds per fixture, yield, scheduler sleep, clock polling without explicit yield for 20 ms; actual timer-frame switch counter increases |
| AVX/FSGSBASE restrictions | Two child #UD faults, exit 134, reaped with baseline resources restored |
| PMM/heap rollback | 40 PMM budgets (24 fail, 16 succeed), 12 heap budgets (6 fail, 6 succeed); exact frame/heap/process baseline after each attempt |
| Partial map failure | Nine budgets across PT boundary; frame baseline restored before address-space Drop |
| PCB/TCB exhaustion | Prepared resources reclaimed; no fake success or residual zombie slot |
| Allocator/FD/VFS limits | Alignment/exhaustion/zero/realloc assertions; FD saturation and repeated invalid VFS handle checks |
| M13 fault containment | Original 13 faults plus two CPU-restriction faults; root/idle and shell preserved |
| Storage safety | Whole writable 64 MiB disposable sentinel unchanged, including repeated boots |

The exact fault sequence is `[14,14,14,13]` repeated three times, followed by `[14,6,6]`; errors are `[5,4,7,0]` repeated three times, followed by `[21,0,0]`. Children, not PID 1, execute all user fixtures. PASS messages alone are insufficient: test assertions inspect saved state bytes, real exit codes, ownership, accounting and switch counts; the external analyzer independently verifies capture values. Screenshots and QMP CPU/PIC dumps accompany serial logs.

Early failures are recorded in build/focused logs: syscall enum/mapping build errors, a missing syscall 35 fixture exit, an excessively expensive PAUSE-based test hitting its bound, and the CPUID regression. The final fixture uses bounded clock polling and actual timer-switch assertions. Old failed captures are not reported as passes.

Final build logs and final captures are listed in the result section appended below. Core emits the existing future-incompatibility notice; no claim of a clean whole-repository lint suite is made.

## Reproduction

From repository root, using nightly Rust/rust-src, GCC/binutils, NASM, QEMU, OVMF, GDB, Python 3, xorriso, dosfstools and mtools:

```sh
make all uefi drivers
bash milestone14-artifacts/build-iso.sh
python3 milestone14-artifacts/verify.py
python3 milestone14-artifacts/verify-low-memory.py
python3 milestone14-artifacts/inspect-live.py
python3 milestone14-artifacts/inspect-live.py max
python3 milestone14-artifacts/analyze-results.py
```

OVMF path: `/usr/share/edk2/x64/OVMF.4m.fd`. The harness bounds prompt waiting to 30 seconds, monitor operations to three seconds, then captures and shuts down QEMU. BIOS boot media use snapshot mode; SATA is a writable disposable image so unintended writes affect its hash. Reproduction overwrites milestone-local diagnostic captures/media, not historical M12/M13 evidence. Both verification/analyzer return nonzero on failed acceptance. PPM screenshots are the direct QEMU captures; PNGs are converted copies.

## Remaining risks and SKIP scope

- BSP only: no SMP shootdowns, remote mapping pinning or extended-state migration protocol.
- XSAVE, AVX/YMM/AVX-512, FSGSBASE and automatic executable TLS are unsupported. Dedicated MMX instructions are not separately exercised; FXSAVE covers their aliased register storage.
- Kernel SIMD/TLS is prohibited by the current preservation design. Future target/code changes need an entry-state protocol and regression gate; disassembly checks do not constitute a formal proof.
- Deterministic OOM covers selected runtime construction paths, not every driver, firmware/UEFI allocation or infallible alloc call. Heap remains fixed 4 MiB with linear scans/coalescing, not a bounded real-time allocator.
- IRQ-masked VFS transactions can delay scheduling; AHCI polling is iteration-bounded rather than wall-clock-bounded. Direct non-VFS device users and malformed filesystem geometry are not comprehensively hardened.
- No formatted-filesystem crash consistency, flush/journal proof, real-hardware campaign, SMP, prolonged soak or complete hostile-binary campaign. Raw disk preservation is narrower than filesystem durability.
- Kernel supervisor direct map remains RWX. Broader UEFI/PE/parser/USB/input risks from the audit remain. Userspace credentials are still root; general application sandboxing is not established.
- Nanosleep is tick-quantized with a 60-second cap; signals/interrupted-sleep semantics and unsupported POSIX/Linux operations remain incomplete. getrandom is not certified cryptographic entropy.

No full OS security or stability claim is made. The next milestone should bound/serialize remaining driver and filesystem work, validate on-disk geometry and loader inputs, and expand failure/soak testing before general untrusted workloads.

## Final results

**PASS:** all ten boot/input configurations and every analyzer check. **FAIL:** none in the final acceptance set. Earlier failed builds/tests are historical diagnostic evidence, not acceptance passes. **SKIP:** XSAVE/AVX support, dedicated MMX workload, whole-kernel/UEFI OOM coverage, SMP/real hardware, prolonged soak and formatted-filesystem power-loss testing; reasons are in `runtime-results.json`.

Final safe-default build: `build-acceptance.log`; UEFI/driver compilation: `build-verified.log`; ISO: `build-iso-acceptance.log`; matrix: `matrix-acceptance.txt`; analyzer: `analysis-final.log`. Flat kernel is **419008 bytes**, below the **589824-byte** BIOS budget. Affected-file rustfmt and whitespace checks pass. ISO's kernel ELF matches the tested build; final hashes are recorded in `final-manifest.json`.

All configurations restore heap-used **0** and process count **1** to their pre-test values. Free-frame baselines are 31168 (BIOS), 31166 (BIOS SATA), 29706 (UEFI) and 29705 (UEFI SATA), unchanged at test completion. Concurrent CPU fixtures produce **20–24 actual timer-frame switches** per matrix boot. The raw disk SHA-256 remains `e4a086fd9edf1890b075a67fa583b1c5f029fa6366e311529392acaafa91f748`.

Separate GDB samples `[TID,PID,idle TID,switches,ticks]`:

- Default: `[1,1,2,233,4751]` → `[1,1,2,233,6911]`.
- Max: `[1,1,2,244,4447]` → `[1,1,2,244,6636]`.

RSP is `0x4fdb30`, inside the reserved bootstrap stack; CR3 is `0x200000`. Samples resolve to keyboard polling called by the root shell. One default sample captures IF clear inside the short keyboard critical section; the later sample has IF set, and continuing ticks prove this is not a terminal interrupt-disabled loop. Switch counts are stable after test children exit because there is no runnable competitor. Timer-frame counters during the concurrent test prove actual preemption. Default CR4 is 0x620 (BIOS) / 0x668 (UEFI); max adds SMEP/SMAP to 0x300620 / 0x300668. CR0 is 0x80010033. OSXSAVE/FSGSBASE/PCID remain clear.

BIOS and UEFI SATA/max PNG screenshots were visually inspected and show `echo isolated`, system ticks, PID 1 running and the returned prompt. Serial logs also record `help`, `sysinfo` and `ps` execution after all faults.

The separate 8 MiB BIOS run reports `heap: cannot reserve contiguous 4 MiB bootstrap heap` and never reports VCL ready. This is **PASS for explicit bootstrap failure**, not boot success. Its timeout exit 124 only bounds diagnostic shutdown; the exact panic log supplies the expected-failure evidence:

```sh
timeout 6 qemu-system-x86_64 -m 8M \
  -drive format=raw,file=build/veyos.img,snapshot=on \
  -display none -monitor none \
  -serial file:milestone14-artifacts/low-memory-serial.log \
  -no-reboot -no-shutdown
```

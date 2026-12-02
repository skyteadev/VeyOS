# VeyOS Milestone M19.2-A — Per-CPU VCL and Userspace Context Infrastructure

**Scoped result: PASS with limitations.** The per-CPU VCL execution identity and syscall-stack selection groundwork builds and passes host and QEMU boot/shell regressions on BIOS and UEFI with KVM and TCG. This does **not** enable or claim userspace SMP. Ring-3 scheduling remains enforced on the BSP until cross-CPU TLB invalidation and safe frame reclamation are implemented and verified.

## Audit and changes

- Replaced process-wide `CURRENT_PID` and `CURRENT_TID` state with per-logical-CPU current identity in `vcl::cpu_local`; globally synchronized PID/TID allocation and the existing locked PCB/TCB tables remain global.
- Added a cache-line aligned CPU execution record. Its stable assembly offsets are compile-time checked. User-RSP scratch, the current task's kernel entry stack, and the TCB destination pointer are CPU local. The task tuple is sequence-published on scheduler switches.
- Changed SYSCALL entry to `swapgs`, save user RSP in the CPU-local record, load that CPU's current task stack, and restore GS state before `SYSRETQ`. `arch_prctl(SET_GS/GET_GS)` addresses the user GS base stored in `IA32_KERNEL_GS_BASE` while in the syscall handler.
- FXSAVE/FXRSTOR remains the x87/SSE state mechanism. FS and user GS are saved/restored according to whether the current GS base is the CPU-local kernel value. AVX, XSAVE and FSGSBASE remain disabled.
- VCL context publication updates current PID/TID, syscall stack and per-CPU TSS.RSP0 as one scheduler transition while local interrupts are disabled by its IRQ-safe lock. TSS selection is logical-CPU aware, and each publication reads back/asserts the selected CPU's RSP0 equals the task stack top.
- Root PID 1 carries a non-owning descriptor for the PMM-reserved bootstrap stack ending at `0x500000`. Other VCL tasks selected by the scheduler must have an owned kernel stack; the implicit bootstrap-stack fallback is removed.
- VCL enqueue, timer scheduling and context scheduling fail closed on non-BSP CPUs. Shared process/thread tables remain globally locked; no duplicate per-CPU process tables were introduced.
- The M19.1 `dispatch` IF invariant is preserved; the separate kernel-worker scheduler's context-switch code was not altered.
- Verified the VCL frame-switch side of the same invariant: `schedule_frame` is reached from the LAPIC interrupt gate, IF is already clear when its IRQ-safe scheduler lock captures RFLAGS, and its unlock therefore leaves IF clear until the replacement IRET frame is installed. Cooperative `schedule()` already releases with IF forced clear and restores the saved state only after its own context resumes.
- Fixed SMP topology publication ordering: `CPU_COUNT` is now the release-published commit marker after APIC-ID records are initialized, including BSP-only fallback. The first final UEFI run caught the prior publication window when a timer interrupt resolved CPU-local identity; the regression was reproduced, corrected, and the affected UEFI 2-vCPU case passed on rerun.

## Architecture invariants

1. A task's PID/TID belongs to its process/TCB. A CPU-local slot describes only the task executing on that logical CPU. IDs remain globally allocated atomically.
2. Current-task and kernel-stack publication occurs on the owning CPU under the scheduler's local interrupt-masked lock. Sequence publication supports coherent diagnostics; it does not replace scheduler locking.
3. Every schedulable VCL thread must own a kernel stack. PID 1 uses a borrowed descriptor over the reserved bootstrap region; dropping the descriptor never frees those frames.
4. TSS.RSP0 and the SYSCALL stack selector are set for the same task before returning to user mode.
5. User GS is active in ring 3. `IA32_KERNEL_GS_BASE` holds the CPU-local pointer. SYSCALL swaps these values; ordinary interrupt paths do not use GS for per-CPU state, so they do not require a GS swap. CPU-local Rust access resolves the validated APIC/logical-ID mapping.
6. Address-space activation and invalidation remain local. No remote shootdown or safe multi-CPU address-space destruction exists; VCL user scheduling is BSP-only.

## Global-state audit disposition

| State | M19.2-A disposition |
|---|---|
| Current PID/TID | Moved from single global atomics into `CpuExecutionState[logical_cpu]`; fault/syscall attribution reads this CPU-local identity. |
| PID/TID allocators | Retained as global atomics so IDs remain unique across all CPUs. |
| Process and thread tables | Retained as shared tables protected by existing IRQ-safe locks; each PCB/TCB remains the owner of its PID/TID and thread resources. |
| VCL `SCHEDULER`, ready queue, idle TID | Remain one global scheduler and are explicitly BSP-only. Non-BSP enqueue/tick/schedule entry is refused. |
| SYSCALL current kernel RSP and user-RSP scratch | Removed as global assembly slots; now selected through per-CPU GS-local storage. Each TCB still has its own saved user-RSP field. |
| TSS.RSP0 | Updated using logical CPU index. AP scheduler does not consume the VCL scheduler or AP TSS stack for userspace. |
| Process address spaces / CR3 | Remain process-owned and locally activated. No remote active-CPU tracking, shootdown, or safe frame reclamation exists. |
| FPU/SSE and FS/GS | FXSAVE state and FS/user GS are TCB runtime state. Per-CPU kernel GS pointer is separate from user GS. |
| VFS/VDFS, AHCI, GPU, allocator/page-table mutation, console/logger | Not declared generally SMP safe; AP kernel-worker scope continues to avoid them. |

## Verification

The reproducible evidence is stored in `milestone19.2-a-artifacts/`.

- Release kernel build with the repository nightly custom target: PASS.
- CPU-local model tests: 6/6 PASS (CPU isolation, task tuple publication, per-CPU syscall-RSP scratch, assembly layout/alignment, concurrent snapshot/interleaving, and topology publication ordering).
- M19.1 queue, MADT, RSDP and trampoline host regressions: 12/12 PASS.
- M17/M18 VDFS host regressions: 19/19 PASS; read-only checker tests: 6/6 PASS.
- Final QEMU TCG matrix: 12/12 PASS in `tcg/tcg-regression-matrix.json`.
- Final QEMU KVM matrix: 12/12 PASS in `kvm/regression-matrix.json`.
- Both matrices run BIOS and UEFI at 1/2/4 vCPUs plus forced-off, GPU, SATA-sentinel, and QMP reset cases. They record QEMU argv, QMP CPU topology, serial boot/shell evidence and kernel-worker `smptest` results.
- Serial logs include existing BSP ring-3 syscall/process integration tests and AP kernel-worker evidence. This verifies syscall entry on CPU0 and kernel-worker scheduling, not ring-3 execution on APs.
- M18 abrupt-stop replay evidence is preserved from `milestone19.2-artifacts/m18-abrupt-replay/`: BIOS QEMU was terminated after durable commit and before home writes; UEFI replay completed; checker reported VDFS v2 clean; exact 35-byte probe SHA-256: `945711e58dd0bf922e2072ccef7715f11d2b7b90ef86515512d2605f9bb5eeee`. This sub-milestone did not change VDFS, and did not rerun that destructive-to-guest but disposable-image scenario.

QEMU matrix PASS means BIOS/UEFI boot and BSP shell continuity. It does not prove multicore userspace, remote TLB coherence, or full-system SMP safety. The repository-wide formatting failure recorded in `MILESTONE_19_2.md` was not rerun or mass-formatted.

Final verification counts: **67 PASS / 0 FAIL / 5 SKIP** for the final host and QEMU test cases. One exploratory UEFI 2-vCPU attempt initially failed due to the topology publication race described above; it was resolved, followed by a focused PASS and the final 12/12 TCG and 12/12 KVM matrices. The five SKIPs are the full M12–M16 matrix, current-submilestone M18 crash replay rerun, external ELF fixture, userspace AP/TLB shootdown tests, and repository-wide formatting check. Prior M18 replay is preserved separately as PASS evidence.

The final BIOS flat kernel is 588,432 bytes against a 589,824-byte loader limit. The current BIOS image boots and passes the matrix, but only 1,392 bytes of raw-kernel headroom remain; the boot loader's size/load constraint is a near-term engineering risk.

## Reproduction

From the repository root (the build command runs inside `kernel/` so its nightly custom-target configuration is applied):

```sh
cd kernel && PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR=/tmp/veyos-m19.2a-target \
  RUSTFLAGS='-C link-arg=-Tlinker.ld -C link-arg=-n -C link-arg=--gc-sections' \
  cargo +nightly build --target x86_64-veyos.json --release
cd ..
python3 milestone19.2-a-artifacts/package_media.py
timeout 120 bash milestone19.2-a-artifacts/run-host-tests.sh
timeout 900 python3 milestone19.2-a-artifacts/run_tcg_matrix.py
timeout 360 python3 milestone19.2-a-artifacts/run_kvm_matrix.py
```

Private media are under `milestone19.2-a-artifacts/media/`. SATA runs use disposable sentinel images under the accelerator-specific result directory. No physical disks or flash target are used.

## Remaining work

- Add address-space references, active-CPU tracking and serialized mapping changes.
- Implement shootdown IPIs with generations, acknowledgements, bounded timeout and frame quarantine before reuse.
- Only after that gate, route ring-3 processes to APs and verify CR3/TLS/FPU/fault/exit/reclamation on 2 and 4 vCPUs.
- Audit and synchronize or explicitly restrict concurrent kernel services before userspace can run on APs.

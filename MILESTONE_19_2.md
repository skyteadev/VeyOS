# VeyOS M19.2 — Userspace SMP Readiness and TLB Coherence

**Outcome: PARTIAL.** The mandatory M19.1 gate was independently rebuilt and verified after fixing a real interrupt/context-switch race. M19.2's core feature—ring-3 processes concurrently scheduled on APs with remote TLB shootdown—remains unimplemented. The kernel was deliberately left in its current BSP-only VCL model; no userspace binary was dispatched on an AP.

## Implemented change

In `kernel/src/smp/scheduler/mod.rs`, `dispatch()` previously released its CPU scheduler lock with the saved interrupt state before executing the context-switch assembly. That restored IF while the old stack was still active but `CpuScheduler.current` already named the next task. A timer/reschedule interrupt in that interval could save the old stack into the next task's context. An independent pre-fix M19.1 UEFI 4-vCPU matrix observed two AP invalid-opcode exceptions with RIP `0x53a` and a worker-test timeout.

The dispatch path now releases the lock while keeping local interrupts disabled through the stack switch. The interrupted context restores its saved IF only after its own stack resumes. A fresh task enables interrupts in `kernel_task_trampoline` after entering on its own stack. This is narrowly scoped and preserves the existing pinned kernel-worker API.

## M19.1 prerequisite verification

After the fix, current source was built into an isolated Cargo target and packaged into private BIOS/UEFI media. Tests used QEMU 11.1.3, 128 MiB, OVMF for UEFI, `pc` for BIOS, and TCG except the explicitly listed KVM subset.

- TCG M19.1 matrix: **12/12 PASS** — BIOS and UEFI 1/2/4 vCPU; forced-off; GPU; SATA sentinel; 2-vCPU QMP reset cases.
- KVM M19.1 subset: **4/4 PASS** — BIOS and UEFI with 2 and 4 vCPUs; `smptest` ran for multicore cases.
- UEFI 4-vCPU TCG repeats: **10/10 PASS**.
- `make m19.1-host-tests`: PASS — queue 3, MADT 4, RSDP 3, trampoline layout 2; M19.1's VDFS host/checker scripts also completed.
- M18 abrupt-stop replay: PASS after correcting an initial harness-only failure caused by a 108-byte UNIX socket path (the first guest reached the shell but QMP could not connect). The successful rerun used `/tmp` QMP sockets. QEMU was killed after durable journal commit and before home writes; UEFI replay completed; host checker reported clean VDFS v2; exact probe was 35 bytes, SHA-256 `945711e58dd0bf922e2072ccef7715f11d2b7b90ef86515512d2605f9bb5eeee`.
- Kernel release build: PASS, isolated at `/tmp/veyos-m19.2-target`.
- `cargo fmt --check`: FAIL due to existing formatting diffs across unrelated files (`kernel/build.rs`, `kernel/src/block.rs`, VDFS and other sources). No repository-wide formatting was applied.

The UEFI 4-vCPU `smptest` reported 22/22 workers reaped, 58 overlapping execution intervals, shared atomic counter 64,460, wakeup success and 704 lock-protected updates under TCG; KVM reported 22/22, 46 overlaps, the same shared counter, wakeup success and 704 locked updates. Per-CPU timer/switch/IPI counters are retained in `milestone19.2-artifacts/stress-results.json`. These metrics establish kernel-worker execution only; they are not evidence for concurrent ring-3 execution.

## Userspace SMP audit

Current VCL state blocks safe AP execution:

1. `kernel/src/vcl/scheduler.rs:77-91,102-125` has one global scheduler, ready queue, root/current TID/PID setup.
2. `kernel/src/vcl/scheduler.rs:192-229,305-357` schedules through global current PID/TID and one global queue.
3. `kernel/src/vcl/arch/x86_64/mod.rs:17-30,85-110` has global syscall user-RSP scratch pointer and kernel RSP; an AP syscall would not select AP-local stack/TLS state.
4. AP-local TSS setup exists, but VCL switches only update the BSP GDT/TSS through its global setter. The `SYSCALL` entry path also requires per-CPU MSR setup and per-CPU stack scratch.
5. `ProcessAddressSpace` at `kernel/src/vcl/memory/address_space.rs:32-41` has owned frames but no stable shared lifetime/refcount, active CPU mask, mapping generation, or address-space mutation lock.
6. Its `invalidate()` is local-only. `Drop` checks only local CR3 before releasing page-table and user frames. `kernel/src/paging.rs` provides local INVLPG and CR3 reload only. No shootdown IPI, remote acknowledgement, quarantine-on-timeout, or safe remote frame-reclamation path exists.
7. User-fault attribution relies on global VCL current-process state, so AP fault isolation is not established.

These are concrete blockers, not just missing polish. Enabling user tasks on APs would risk using another CPU's syscall stack, misattributing faults, racing shared process state, stale TLB translations, and reusing live frames. Therefore no AP ring-3 launch or shootdown mock-only substitution was added.

## Test summary

See `milestone19.2-artifacts/` for machine-readable evidence. Counts describe executed checks, not acceptance completion.

- PASS: isolated release build; M19.1 TCG matrix (12); M19.1 KVM subset (4); UEFI 4-vCPU repeat (10); M19.1 host suites; M18 abrupt replay.
- FAIL: M19.2 ring-3 concurrent execution; per-CPU user context/CR3/TLS path; production TLB shootdown and reclamation; repository `cargo fmt --check` (pre-existing diffs).
- SKIP: AP userspace fault/exit/stress tests and full historical M12–M16 16-case matrix in this turn; executing AP user tests without the missing isolation mechanisms is unsafe. Historical passing records are not presented as current reruns.

`milestone19.2-artifacts/results.json` has execution-attempt counts **6 PASS / 3 FAIL / 4 SKIP**. The FAIL attempts include the pre-fix UEFI #UD reproduction, the initial M18 harness socket-path issue (both subsequently corrected), and the pre-existing formatting check. The three unimplemented ring-3/TLB scenarios are SKIP because they were not run. Separately, the acceptance table records unmet M19.2 criteria as FAIL. `regression-matrix.json` reports **5 PASS / 1 FAIL / 2 SKIP** for the final prerequisite/regression set; its FAIL is the formatting check, not a guest boot test.

## Reproduction

From repository root:

```sh
PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR=/tmp/veyos-m19.2-target \
  RUSTFLAGS='-C link-arg=-Tlinker.ld -C link-arg=-n -C link-arg=--gc-sections' \
  cargo build --manifest-path kernel/Cargo.toml --target kernel/x86_64-veyos.json --release
make m19.1-host-tests
timeout 360 python3 milestone19.2-artifacts/run_tcg_matrix.py
timeout 180 python3 milestone19.2-artifacts/run_kvm_matrix.py
M18_RUN_ID="m192-repro-$(date +%s)" timeout 240 python3 milestone19.2-artifacts/m18-abrupt-replay/crash-replay-test.py
```

The runners use private rebuilt BIOS/UEFI media under `milestone19.2-artifacts/prerequisite-fixed/` and record full QEMU argv in their JSON outputs under `tcg/` and `kvm/`. The M18 command requires the copied disposable token and private disk/firmware inputs under `m18-abrupt-replay/`; a unique run ID prevents image overwrite. It creates a new disposable image and terminates QEMU abruptly at the durable commit point. Do not point it at a real disk.

## Remaining M19.2 work / next milestone

M19.2 is not accepted. Implement in this order: (1) convert VCL current task and syscall/TSS state to per-CPU ownership; (2) add address-space references, active-CPU tracking and serialized map mutation; (3) implement a dedicated shootdown IPI mailbox/generation/ack protocol with bounded timeout and frame quarantine; (4) route user tasks with explicit CPU affinity and BSP-only syscall service restrictions; (5) test process-specific CR3, FS/GS/FPU, syscall return and AP fault attribution; (6) only then run ring-3 isolation and process-lifecycle stress on KVM and TCG. Keep userspace on CPU0 until these gates pass.

## M19.2-A follow-up

The first prerequisite item—per-CPU VCL identity and syscall/TSS stack groundwork—has been implemented and verified as scoped work. Userspace remains BSP-only: active address-space CPU tracking, cross-CPU TLB shootdown, acknowledgement and safe remote frame reclamation remain incomplete. See `MILESTONE_19_2_A.md` and `docs/arch/MULTICORE_READINESS.md` for updated details and evidence.

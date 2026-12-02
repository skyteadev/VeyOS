# Milestone 12 — Boot-to-Shell Recovery

Date: 2026-10-08. Scope: targeted recovery of the audited snapshot; existing workspace changes preserved. No physical disks, flash, clean target, or untrusted executable execution. Historical audit captures remain in `audit-artifacts/`; new evidence is in `milestone12-artifacts/`.

## Result and acceptance

The default image boots into an interactive shell on BIOS and OVMF, with and without QEMU's `ich9-ahci` and a disposable SATA disk. Both embedded, trusted user programs execute in child processes and exit 0. QMP keyboard input executes `help`, renders its command list, and returns to the prompt. This is backed by screenshots, CPU samples and assertions, not just initialization status text.

| Acceptance criterion | Result | Evidence |
|---|---|---|
| BIOS, no SATA | PASS | `bios-serial.log`, `bios-state.json`, `bios.png` |
| BIOS, SATA | PASS | `bios-sata-serial.log`, `bios-sata-state.json`, `bios-sata.png` |
| UEFI, no SATA | PASS | `uefi-serial.log`, `uefi-state.json`, `uefi.png` |
| UEFI, SATA | PASS | `uefi-sata-serial.log`, `uefi-sata-state.json`, `uefi-sata.png` |
| Both embedded programs execute and terminate | PASS | Hello greeting, sched-test output, separate child exit records; root asserts Zombie/exit 0 before reaping |
| VCL initialization completes | PASS | `[VCL] Ready` followed by working shell in all configurations |
| Interactive shell prompt and command execution | PASS | QMP sends individual `help` keystrokes; command log, help display and second prompt |
| Root and permanent idle survive | PASS | Root/idle termination attempts rejected; live-thread assertions, current PID/TID 1 and idle ID 2 in GDB |
| Timer and switching remain operational | PASS in bounded tests | Live worker is preempted; root/worker sleep and wake; switch counter increases. Tick advances between GDB samples after shell entry |
| No unexpected panic, deadlock or terminal halt | PASS in bounded tests | All assertions complete, shell accepts input, CPU executes shell with IF enabled; no dead-thread resumption |
| Disk data survives reboot | PASS for raw sentinel data | Full 64 MiB SHA-256 unchanged after SATA boots and second BIOS/UEFI cold boots, without SATA snapshot mode |
| No critical regression introduced | None observed in scope | Six boot/input runs, lifecycle and frame-baseline assertions. Not a proof against every possible regression |

Unverified: real hardware, SMP, long-duration soak, abrupt power loss, persistence of a formatted VDFS workload, adversarial executable/syscall inputs, exhaustive allocation-failure injection, FPU/SIMD/TLS switching. The disk test uses nonzero sentinel data in every sector, including LBA 100 and filesystem-header locations; it proves byte preservation, not filesystem crash consistency. The two reboot cases are fresh QEMU instances using the same attached disk, not the shell's reboot command.

## Targeted changes

- `kernel/src/drivers/ahci.rs:540`, `kernel/Cargo.toml`: normal discovery only initializes and IDENTIFYs the drive. AHCI write/readback and VDFS format tests require the explicit `disposable-disk-tests` feature. No boot-time installation/truncation of `/bin` files. `Makefile` exposes `KERNEL_FEATURES`; default is empty.
- `kernel/src/vcl/process.rs`: PID allocation starts at 2; PID 1 cannot exit. Root and idle are registered in PID 1's thread list. Reaping skips the current process and first retires off-stack dead threads.
- `kernel/src/vcl/exec.rs:205`: embedded hello/sched-test use independent scheduler-managed children. The root address space is never replaced by a boot integration test. Assertions check child IDs, exit status, root identity and full frame-count restoration. Invalid ELF rejection also checks frame rollback. `exec_elf` retains its result signature and now runs a child through the scheduler. Removed the obsolete global saved-stack escape and direct test-entry assembly.
- `kernel/src/vcl/thread.rs:434`, `:503`, `kernel/src/vcl/scheduler.rs:418`: terminating the current thread leaves its TCB/context/stack allocated until a different thread reaps it. The dead thread switches using its still-live context and cannot return to execution; unexpected resumption panics. Noncurrent threads can be reclaimed immediately. Root and idle termination is rejected.
- `kernel/src/vcl/scheduler.rs:304`, `kernel/src/vcl/arch/x86_64/context.rs`: cooperative switches keep IF masked from scheduler identity/TSS/syscall-stack updates through complete target restoration. Unlocking the scheduler does not enable interrupts before assembly. A resumed cooperative caller restores its prior IF. Ring 0 and Ring 3 use a complete IRETQ restore; the old partial POPFQ/RET path is gone. Cooperative preservation follows the SysV callee-saved contract; interrupted contexts preserve all GPRs.
- `kernel/src/vcl/thread.rs:479`: due sleepers are collected under the thread lock, then wake callbacks run after releasing it, eliminating recursive acquisition. Tests exercise the actual timer path, not just state setters.
- `kernel/src/pmm.rs:56`: reserve linked kernel sections, low boot memory, the entire bootstrap stack `0x4f0000..0x500000`, and the boot driver before heap allocation. Bitmap allocation/free/reservation is protected against timer preemption. Corrected the IRQ-lock assembly's `nostack` annotation on PUSH/POP.
- `kernel/src/vcl/arch/x86_64/mod.rs:144`: alignment padding plus the seventh argument keeps RSP 16-byte aligned before calling the Rust syscall entry. Fresh kernel threads start at stack-top minus 8 with a synthetic return target. UEFI enters `_start` with the same SysV entry alignment.
- `kernel/src/vcl/memory/stack.rs:107`, `memory/address_space.rs:447`: kernel stacks free their owned frames on Drop, only after safe retirement. Teardown also frees private high user-stack trees without freeing cloned kernel trees. Process construction prepares fallible image/stack resources before allocating the PCB and rolls back a PCB if thread allocation fails.
- `kernel/src/vcl/tests.rs:252`: a real child kernel thread sleeps, wakes, spins without yielding, is preempted, returns through the kernel-thread trampoline and exits. Tests reject root/idle termination, verify current identities, verify switch/tick progress, and assert resources return to baseline. Eight VCL tests now run.
- PS/2 recovery: the active VDBA driver owns port 0x60 and decoding; the shell drains its event queue. Removed duplicate legacy decoding of the same byte. IRQ1 checks output-full/auxiliary status to reject stale reads; legacy polling/buffer operations mask interrupts. Before the fix `help` became `hhheeelllppp`; final screenshots show correct help output. Relevant VDBA ISR calls clear DF before Rust.
- Shell logs prompt readiness and received commands to COM1 for reproducible input checks. The BIOS build rejects a flat kernel exceeding its 589824-byte loader budget. Linker read-only/data sections are aligned to 16 bytes to satisfy the observed compiler requirements.

## Build and runtime evidence

`build-p0.log`: P0 compiles; first runtime progresses into a child but exposes bootstrap stack corruption (`p0-bios-serial.log`). `build-abi.log` and `abi-bios-serial.log`: reserve/alignment/atomic restore reaches shell. `build-lifecycle.log`, `build-regression.log`: cleanup and real lifecycle tests pass. Early keyboard input test fails, leading to the focused PS/2 fix. Final `build-final.log`, `build-default-restored.log`, `matrix-acceptance.txt`, `results.json` contain the accepted default build and matrix. `build-return-abi.log` verifies the kernel-return trampoline. `build-final-verified.log` and `build-diagnostic-final.log` verify the final default and diagnostic configurations; destructive diagnostics were not executed.

Final default flat kernel is 561632 bytes, below the BIOS budget. Linker section alignment was corrected to 16 bytes, removing the alignment warning. The toolchain core future-compatibility notice remains. Tool versions are recorded in the original audit's dependency evidence.

GDB `live-0.log` / `live-1.log` samples show `shell::run`, RSP `0x4fd9c0` inside the reserved bootstrap stack, IF enabled, CR3 `0x200000`, current PID/TID 1, idle ID 2, and 15 completed switches. Ticks increase 4812 → 6959. No other thread is runnable once tests finish, so the switch counter is expected to remain unchanged while the shell polls; the earlier live-worker regression verifies preemption when there is runnable competition. The corresponding symbol-address map is `live-symbols.json`.

QEMU verification waits at most 30 seconds for the prompt, uses 3-second QMP socket timeouts, sends `help`, captures registers/PIC/display, quits, and hashes the SATA file. The SATA file is attached writable without an overlay so a write regression changes the hash. The BIOS boot image uses a QEMU snapshot to protect the boot image. OVMF firmware is `/usr/share/edk2/x64/OVMF.4m.fd`.

## Exact reproduction

Run from the repository root with the dependencies listed in the audit:

```sh
make all uefi drivers
bash milestone12-artifacts/build-iso.sh
python3 milestone12-artifacts/verify.py
python3 milestone12-artifacts/inspect-live.py
```

The ISO script constructs only its own `milestone12-artifacts/iso/` files, avoiding `make iso`'s deletion of existing build directories. The verification script creates its own `disposable-sata.img` if absent and never names a physical device. Re-running updates its diagnostic logs/screenshots; copy evidence to a new directory first if retaining multiple runs. The first disk creation puts a deterministic nonzero sentinel in every 512-byte sector. Exact QEMU arguments, disk hashes, registers and results are stored in each `*-state.json`.

Optional screenshot conversion (Pillow):

```sh
python3 - <<'PY'
from pathlib import Path
from PIL import Image
for p in Path('milestone12-artifacts').glob('*.ppm'):
    Image.open(p).save(p.with_suffix('.png'))
PY
```

Compile-only verification of the destructive diagnostic configuration:

```sh
make kernel KERNEL_FEATURES=disposable-disk-tests
# Restore the safe default before any ordinary run or ISO generation:
make all
```

**Only boot a diagnostic-feature image with a disposable virtual disk. It intentionally overwrites sectors and formats VDFS.** Do not use an existing disk, physical disk or flash target. The supplied normal verification script expects the safe default and sentinel preservation; it is not a destructive-diagnostic runner.

## Remaining risks and next milestone

VeyOS does **not** have secure userspace. Audit issues 1 and 4 remain critical: user-pointer validation can accept supervisor memory, and mapping APIs can overwrite/shared-map kernel structures. Extended CPU/TLS state, allocator alignment above 16, unchecked ELF/PE and UEFI input/allocation handling, VDFS validation/device serialization, partial construction under resource exhaustion, and incomplete syscall semantics remain unresolved or only partially addressed. A private CR3 or pointer range self-test does not prove isolation; the misleading old test labels were narrowed accordingly.

The next milestone should fix checked user copies and per-process page-table ownership/permissions, reject replacement of supervisor mappings, and add adversarial bounds/mapping tests before allowing untrusted programs. Follow with fault/OOM injection and proper wait/reaping semantics, then FPU/TLS support and filesystem persistence tests. This milestone's PASS results apply to the tested single-CPU QEMU configurations and trusted embedded programs.

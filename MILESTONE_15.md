# Milestone 15 — VCL process and syscall compatibility

Date: 2026-10-08. Scope: the existing BSP Rust `no_std` kernel and current working tree. AGENTS.md, Makefile, M12–M14 reports, audit and latest M14 evidence were read before changes; the complete canonical VCL module tree and relevant VFS/userland paths were inspected. Existing unrelated workspace modifications were preserved. No physical disks, flash, clean, package installation or architecture replacement were used.

## Implemented boundaries and behavior

The existing process/thread tables, scheduler, private PML4 slot, checked user copies and FXSAVE runtime remain the architecture. Native and Linux adapters translate into shared syscall implementations; executable preparation is separate from ABI selection. Windows/Posix dispatch now returns ENOSYS instead of synthetic Windows syscall mappings. PE/package code remains parsing/detection scaffolding, not an execution/runtime-resolution engine. WLink/WinL were not implemented.

| Area | Concrete changes and source |
|---|---|
| Process ownership | `kernel/src/vcl/process.rs:186`: explicit retained FD inheritance, credentials/CWD inheritance and cleanup if PCB allocation fails |
| Exit/orphans | `process.rs:253`: close owned resources, terminate threads, adopt children into PID 1 and wake the waiting parent |
| Zombies/wait | `process.rs:300,330`: off-stack resource reaping; preserve exit status for live user parents; specific PID or any child (`-1`), WNOHANG, ECHILD, real blocking; copy status and consume zombie under one IRQ-safe process lock |
| Failed creation | `process.rs:319`, `exec.rs:36`: failed thread binding removes the unpublished child and inherited references instead of leaving a waitable fake exit |
| Exec | `exec.rs:155,191`: prepare a new image/stack before commit; preserve PID, parent, credentials, CWD, FD table and kernel stack; change CR3 before dropping old ownership; reset FPU/TLS and enter the new image through the existing atomic IRET switch |
| Arguments | `syscall.rs:64`: snapshot bounded argv/envp arrays into fallible kernel buffers; reject bad pointers/overflow/unterminated vectors before loading; explicitly drop snapshots before successful exec abandons its syscall stack |
| FD descriptions | `vfs/file.rs`, `vcl/io.rs`: reference-counted VFS open descriptions with a shared cursor; dup/dup2 and explicit inheritance retain ownership; final close releases it; FD tables close their resources on Drop |
| Pipes | `vcl/ipc/pipe.rs`: eight 512-byte ring buffers with owned read/write endpoints; empty/full blocking, wakeup, EOF, EPIPE, partial transfers, slot reuse and FD-allocation rollback |
| Wake safety | `scheduler.rs`: wake only currently blocked, live threads; `ipc/wait_queue.rs`: callbacks after releasing its lock and duplicate waiter rejection |
| File ABI | `syscall.rs:395`: Linux x86_64 stat/fstat serialize 144 bytes; Native VclStat remains 88 bytes; character devices enforce their open access mode; negative/overflowing seek is rejected |
| Cursor serialization | `vfs/mod.rs`: IRQ-masked serialization covers complete read/write/seek transactions, avoiding stale cursor snapshots under BSP preemption; this does not provide SMP support or solve driver latency |
| CWD and shell | `syscall.rs:510`: normalize and validate directory changes and execute permission; shell supplies argv[0] on spawn and runs the off-stack reaper while polling |
| ELF/PE rejection | `loader/elf.rs:74`: class, version, OSABI, header sizes, bounded phdr count, readable/representable segment flags and alignment congruence; reject dynamic/interpreter/TLS requirements; validate a mapped PHDR table and represent an unmapped table as AT_PHDR=0. PE parsing checks the optional-header bounds and entry arithmetic |
| Fault status | `vdba/interrupts/idt.rs`: retain the legacy vector-based debug exit code for M13/M14 tests, but wait reports conventional fatal signal numbers (e.g. SIGILL=4, SIGSEGV=11) |
| Honest unsupported behavior | fork/clone, futex, clear-child-TID registration, robust lists, resource limits, networking and unsupported ABI operations return ENOSYS |

PID 1 is the permanent shell/init. It automatically reaps its uncollected children and adopted orphans; a live userspace parent retains its child status until wait. Userspace processes currently have one thread. Exec explicitly rejects multi-threaded processes. This is a documented small-process model, not complete POSIX lifecycle or fork compatibility.

### Native and Linux syscall contracts

Hardware entry selects `Process.abi`; ELF OSABI 0/3 selects the supported Linux-number subset and project-private OSABI **0xfe** selects Native. All entries use RAX for number and RDI/RSI/RDX/R10/R8/R9 for arguments; success is nonnegative and errors use negative Linux errno values.

Native numbers 0–40 retain their old mapping in `compat/native.rs`. Additions:

| Number | Operation | Arguments |
|---|---|---|
| 41 | spawn | path, argv, envp |
| 42 | exec | path, argv, envp |
| 43 | wait | pid, optional status, options, rusage=0 |
| 44 | pipe | writable `int[2]` |
| 45 | arch_prctl | code, address |

Linux uses ordinary x86_64 numbers where implemented: pipe=22, execve=59, wait4=61, dup=32, dup2=33, etc. **0x56455901 is a VeyOS spawn extension, not a Linux syscall.** fork/clone remain ENOSYS. dup3 supports flags=0 only; CLOEXEC/fcntl/nonblocking modes are not implemented. Wait supports positive PID or -1 and options 0/WNOHANG=1; process-group waits and nonzero rusage return ENOSYS, unsupported option bits EINVAL. Exit status is `(code & 255) << 8`; a fatal user fault uses the signal number in the low bits. Signals are not delivered asynchronously.

Inputs are UTF-8; path storage is 128 bytes, argv/envp each have at most 16 strings, each string at most 255 bytes, and each vector at most 2048 stored string bytes. The initial stack still enforces the M14 4096-byte aggregate construction budget. Images are capped at 64 KiB and read to EOF; oversized/truncated/unsupported images fail without replacing the process. Userspace is restricted to the M13 region `[0x8000000000, 0x10000000000)`; a conventional ELF linked at 0x400000 cannot run unchanged.

### External filesystem execution

`userland/compat_test/` produces two independently linked static GCC ELFs, Linux and Native. Neither executable is included in the kernel. An explicit QEMU `-fw_cfg name=opt/veyos/compat.elf,file=...` supplies the artifact through the firmware configuration device. `vfs/bootfs.rs` reads it without DMA and exposes an immutable optional `/boot/compat-test` mount. Loading follows **VFS open/read/close → ELF validation → private mappings → stack → scheduled Ring 3**. The same file is then launched using the interactive shell `spawn /boot/compat-test`.

The transport follows the [QEMU fw_cfg specification](https://www.qemu.org/docs/master/specs/fw_cfg.html). It is an opt-in diagnostic transport and a small read-only filesystem, not a general initrd/archive filesystem, SATA installation, persistent writable root or WLink. Without that fw_cfg file, ordinary boot explicitly SKIPs external ELF diagnostics and still reaches the shell. The resident BootFS buffer is included in the M15 memory baseline.

## Verification and evidence

Final results: see `milestone15-artifacts/results.json` for individual boot checks and `verification.json` for independently checked fault records, control-register bits and accounting. `final-manifest.json` identifies exact kernel, BIOS image, ISO and external ELF bytes. Serial logs, guest-error logs, QMP register/PIC state, display captures and GDB samples are retained beside them.

The matrix comprises the ten M14 configurations, Native ABI on BIOS/UEFI default CPU and BIOS/UEFI SATA/max CPU, plus BIOS/UEFI without the optional ELF (16 total). All runs are bounded. SATA uses one disposable writable 64 MiB image with nonzero sentinels in every sector; full SHA-256 hashes are compared after each boot and repeated cold boot. BIOS boot media use snapshot mode. No physical media are accessed.

The externally compiled fixture is trusted test code. Each full configuration runs it twice during diagnostics and once through shell input. Each execution verifies eight child producer/consumer cycles and status 37, shared VFS offsets after inheritance and dup, access-mode rejection, pipe capacity/EOF/EPIPE, full FD and pipe-slot exhaustion/rollback, safe kernel/cross-page pointers, invalid syscall/FD/vector rejection, a faulted child followed by continued execution, inherited CWD, then same-PID exec with argv/envp, surviving FD, reset FPU/TLS and normal exit 0. Kernel tests also verify parent adoption and resource accounting, malformed ELF/PE rejection, 40 PMM and 12 heap budgets during exec preparation, and non-root spawn failure with exhausted TCB slots and inherited file resources.

M12–M14 tests remain wired and are required by the matrix: root/idle preservation, fresh-thread return and timer preemption, per-page ownership/copies/permissions/huge guards, repeated faults/NX, heap alignment/fragmentation/exhaustion, process/stack/table allocation rollback, concurrent FPU/TLS preservation and AVX/FSGSBASE restrictions. The old ENOSYS expectations for exec/wait were replaced by invalid-pointer/argument/ECHILD checks; clear-child-TID registration is now honestly unsupported. This does not remove the earlier isolation or CPU-state assertions.

| Acceptance area | Final status |
|---|---|
| BIOS/UEFI, ±SATA, default/max, SATA reboot | **PASS: 16/16 final configurations**, including 14 provisioned and two ordinary no-module boots |
| Original hello and scheduler ELF, interactive help/echo/sysinfo/ps | **PASS: all 16** |
| External static ELF, Linux/Native dispatch, shell spawn | **PASS: all 14 provisioned**; **SKIP: two explicitly unprovisioned** |
| Spawn/exit/wait, ownership, pipe blocking and faults | **PASS**, checked bytes, statuses, allocation rollback and faults |
| Process PMM/heap reclamation and live root/idle/timer | **PASS**, exact counters and default/max GDB snapshots |
| Non-destructive SATA boot | **PASS**, unchanged full writable image hash across SATA boots/reboots |
| M14 low-memory bootstrap failure | **PASS**, expected explicit bootstrap failure; not boot success |
| fork, dynamic/glibc, Windows, WLink/WinL, packages | SKIP: unsupported |
| SMP, physical hardware, long soak, formatted VDFS power-loss behavior | SKIP: not tested |

Final FAIL count: **0**. BIOS flat binary: **449,416 bytes** (loader limit 589,824). M15 accounting remains `[31168 frames, 4784 heap-used bytes, 1 process]` for BIOS and `[29706, 4784, 1]` for UEFI; SATA baselines are respectively 31166 and 29705 frames. The 4784-byte allocation is the permanent immutable BootFS image. M14 baseline/final remains heap-used=0 before provisioning.

Each provisioned run contains 18 expected process-local faults (15 retained M13/M14 tests and three SIGILL fixture children); unprovisioned boots contain the original 15. Each provisioned configuration collects 24 real child exits with code 37 and verifies three successful same-PID execs. Across the 14 provisioned cases this is 336 producer exits and 42 execs. GDB default samples keep identities `[1,1,2]` and advance ticks 4740→6906; max samples advance 4670→6835. Earlier workload counters confirm real context switches (532 default, 531 max), while shell-only samples need not switch to idle.

SATA SHA-256 before/after: `e4a086fd9edf1890b075a67fa583b1c5f029fa6366e311529392acaafa91f748`. The sentinel image is unformatted; its survival does not certify formatted VDFS correctness or power-loss persistence.

### Failures discovered and repaired

The first external exec test reached its user PASS text but failed kernel memory accounting. The non-returning exec discarded argv/envp Vec values on the old kernel stack without Drop. Exec now separates preparation from commit and releases snapshots before IRET. The initial failing serial log is retained as `initial-exec-leak-serial.log`; final tests require exact heap and frame reclamation after each run.

A diagnostic harness edit introduced a tuple JSON key; it was corrected (`initial-harness-failure.log`). Chdir initially used the PCB's 128-byte bound for a VFS normalizer requiring a 256-byte scratch array; the build rejected this (`chdir-build-failure.log`). The scratch and final stored CWD have separate checked bounds. Runs made before these fixes are historical FAIL evidence, not final acceptance results.

## Remaining risks and next milestone

No production readiness, complete POSIX/Linux/glibc compatibility or general userspace security certification is claimed. Existing audit risks remain: supervisor kernel RWX direct mappings, BSP-only ownership and TLB rules, mandatory soft-float/TLS-free kernel code, optional read-only boot namespace rather than a usable writable no-SATA root, incomplete VDFS geometry/typed parsing and cache-flush/crash guarantees, direct non-VFS driver aliases, long IRQ-masked VFS operations, incomplete UEFI/whole-kernel OOM coverage and limited device testing. Legacy PIT/fallback Rust interrupt wrappers still lack an explicit CLD; active LAPIC/keyboard/fault entry paths contain CLD, but a broader DF interrupt campaign is unverified. Console input still polls and can return zero when no key is ready. File open mode/append/metadata semantics and syscall resource policy remain incomplete outside the specifically tested subset.

**Recommended M16:** a validated owned filesystem/backend and structured blocking I/O. Implement safe VDFS decoding/geometry/flush and error propagation, a useful read-only initrd/RAMFS namespace with directory enumeration, correct file mode/append/CLOEXEC/fcntl semantics, console wait queues, and longer concurrent spawn/exec/pipe/disk stress. Define signal/kill/cancellation and wait-group behavior before adding fork or dynamic linking. Keep WLink/WinL as consumers of these loader/ABI/runtime boundaries.

## Exact reproduction

From the repository root; tools must already be installed (nightly Rust/rust-src, GCC/binutils, NASM, QEMU, GDB, xorriso, mtools, dosfstools, OVMF).

```bash
timeout 120 make
timeout 120 make uefi drivers
timeout 90 bash milestone15-artifacts/build-iso.sh
timeout 420 python3 milestone15-artifacts/verify.py
timeout 30 python3 milestone15-artifacts/inspect-live.py
timeout 30 python3 milestone15-artifacts/inspect-live.py max
timeout 15 python3 milestone15-artifacts/verify-low-memory.py
python3 milestone15-artifacts/analyze-results.py

# Focused tests overwrite their own results.json; rerun the full matrix afterward.
timeout 55 python3 milestone15-artifacts/verify.py bios bios-native

# Interactive external Linux fixture; use compat-native to select Native ABI.
qemu-system-x86_64 -m 128M \
  -drive format=raw,file=build/veyos.img,snapshot=on \
  -fw_cfg name=opt/veyos/compat.elf,file=userland/compat_test/compat-test \
  -serial stdio -no-reboot -no-shutdown
# In the shell: spawn /boot/compat-test
```

The ISO builder writes only its own diagnostic ESP/ISO. Re-running scripts overwrites their diagnostic logs/images; prior milestone evidence is kept in its original directories. No flash/clean/destructive storage command is needed.

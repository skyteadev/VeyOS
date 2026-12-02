# VeyOS repository audit and kernel verification

## M17 update — VDFS fault handling and safe mount (2026-11-15)

M17 adds an opt-in deterministic block-device fault wrapper, mount-time VDFS v1 directory-graph validation, rejection of dirty filesystems, and a host-side read-only checker. VFS no longer marks a filesystem clean after I/O or metadata-corruption errors. The shell reports rejected media without suggesting automatic formatting. Existing on-disk v1 structures remain unchanged.

Evidence: `milestone17-artifacts/host-tests.log` (10 Rust host tests), `checker-tests.log` (5 checker tests, including 256 seeded header mutations), `crash-consistency.json` (operation-boundary and unmount flush cuts), `persistence-e2e.json` / serial logs / `fsck-valid.json` (BIOS seed, successful flush, QMP clean stop, UEFI remount; exact data checks), and `regression-matrix.json` (16 BIOS/UEFI, CPU, fixture and SATA profiles plus sentinel hashes). Aggregate truth is in `milestone17-artifacts/results.json` and `acceptance.json`.

The guarantee remains narrow: successful `fsync`/`fdatasync` means VDFS writes and the block-device flush returned success; both syscall variants flush the whole device. QEMU clean-reboot persistence passed. VDFS v1 has no journal, and dirty mounts are rejected; no write replay, automatic repair, torn-write handling, or sudden-power-loss guarantee exists. The checker is read-only. Partial-block and real-device failure injection were not run. See [MILESTONE_17.md](MILESTONE_17.md).

Audit date: 2026-10-08. Scope: current working tree, not HEAD. The workspace already contained extensive modified, deleted and untracked source files. No kernel, loader, assembly, configuration or documentation source was patched during this audit. Builds regenerated normal build outputs; diagnostic scripts, logs, images and this report were added. No physical disk access, flash target, clean target or destructive cleanup was performed.

## Milestone 16 status update (2026-10-25)

[MILESTONE_16.md](MILESTONE_16.md) records targeted VDFS v1 and flush hardening. The existing v1 layout is preserved. Mount now checks checked disk geometry, metadata counters/ownership, inode and extent bounds, directory records, and allocated data ownership before marking the filesystem dirty. Rejected corruption images remain unchanged. Bitmap/extent arithmetic, unaligned metadata access, extent coalescing, allocation rollback for tested exhaustion paths, and zero-fill on sparse/truncate growth are covered by boot-time in-memory regressions.

`BlockDevice::flush` no longer silently succeeds when unsupported. VDFS sync/unmount propagate errors; AHCI issues the ATA cache-flush command when IDENTIFY indicates it is required and supported. Native syscall 46 and Linux `fsync`/`fdatasync` 74/75 route through serialized VFS sync. A disposable-only diagnostic build plus explicit fw_cfg token gates formatting/seeding. A deterministic BIOS seed → successful flush → clean QEMU stop → UEFI remount verified three files / 78,210 bytes and a userspace `fsync` file. This establishes tested clean-reboot persistence on QEMU only, not power-loss durability.

Final M16 verification: BIOS and UEFI/drivers builds pass; VDFS/VFS self-tests pass; the M15 regression harness passes 16/16 configurations, including SATA sentinel full-image hash checks, scheduler/pipe wakeups and root/idle liveness. Exact evidence and per-test PASS/FAIL/SKIP are in `milestone16-artifacts/results.json`, `acceptance.json`, `regression-matrix.json`, serial/debug logs and QMP captures. No physical disk was accessed and no flash command was run.

Remaining risks: no journal or atomic multi-block update protocol, arbitrary partial device write failure is not transactionally rolled back, no actual read/write error injection, power-loss and real hardware semantics are unverified, VFS mount-per-operation repeats expensive metadata validation, SMP/concurrent mutating filesystem stress is absent, and some VDFS operation edge cases require broader coverage. `fdatasync` currently flushes at the same whole-device scope as `fsync`. Recommended M17 is a persistent mount/cache lifetime plus a separately designed transaction/journal format proposal and systematic block-fault/property testing. No production readiness or power-loss guarantee is claimed.

## Milestone 15 status update (2026-10-08)

[MILESTONE_15.md](MILESTONE_15.md) records the current VCL process/syscall subset and supersedes earlier exec/wait/FD status. Spawn inherits retained file descriptions, credentials and CWD; failed construction rolls ownership back. Live user parents retain zombie statuses until specific/any-child wait, including WNOHANG and fatal fault status. Exit adopts orphans into PID 1; shell-side off-stack reaping preserves root/idle. Transactional single-threaded exec preserves PID/FD/CWD and resets FPU/TLS before IRET. The first exec diagnostic exposed abandoned argv/env heap ownership; the corrected prepare/commit boundary passes exact accounting and injected allocation failures.

VFS open-description references now support shared offsets across inheritance and dup/dup2. Bounded anonymous pipes implement empty/full blocking, wakeup, EOF, EPIPE and descriptor/slot rollback. Native syscall translation is separated from Linux translation; hardware dispatch uses the image-selected ABI. Linux stat/fstat use their 144-byte wire layout rather than Native's 88-byte layout. Windows/Posix entry paths and unsupported Linux semantics return ENOSYS. ELF dynamic/interpreter/TLS requirements remain rejected; malformed ELF alignment/header cases and truncated/overflowing PE entry metadata are tested.

An independently compiled static ELF is supplied externally through an explicit QEMU fw_cfg item and exposed by a small read-only BootFS. It is opened/read through VFS, scheduled in Ring 3, spawned by the interactive shell, waits for real pipe-producing children and replaces itself through exec. This is neither an embedded executable fallback nor a general persistent/root filesystem. Ordinary BIOS/UEFI boots without the item explicitly skip external diagnostics and still reach the shell. Native ELF OSABI 0xfe and Linux-number extension 0x56455901 are VeyOS-specific contracts, not general Linux compatibility.

**Final verification: 16/16 configurations PASS; zero final FAIL.** This includes the ten M14 BIOS/UEFI/default/max/±SATA/reboot cases, four Native ABI cases and two no-module smoke cases. All retained M12–M14 regression checks pass. Fourteen provisioned cases also verify external execution, same-PID exec, status/FD/CWD ownership, pipe data/wakeups, fault recovery and OOM rollback. PMM/heap/process accounting returns exactly to baseline; independent default/max GDB samples preserve root/idle and advancing ticks. Full writable SATA hashes remain unchanged. Evidence: `milestone15-artifacts/results.json`, `verification.json`, `final-manifest.json`, serial logs, CPU state and screenshots. The report distinguishes repaired initial FAIL evidence from final acceptance.

**Limits remain:** no fork/clone, dynamic linking/glibc, Windows/WLink/WinL/package runtime, general signal delivery, wait groups/rusage, CLOEXEC/fcntl or nonblocking modes. Console input remains polling. Writable no-SATA root, file mode/append semantics, disk geometry/parser/flush/crash safety, direct driver ownership, IRQ latency, SMP, whole-kernel/UEFI OOM and extended hardware/hostile-input testing remain incomplete. Legacy PIT/fallback entry CLD coverage remains a source-level risk; active LAPIC/keyboard/fault paths contain CLD. No production-readiness, POSIX-compliance or general secure-userspace claim is made. Historical findings and line references below remain unchanged as the pre-fix audit record.

## Milestone 14 status update (2026-10-08)

[MILESTONE_14.md](MILESTONE_14.md) documents runtime hardening and supersedes earlier FPU/TLS/allocator status. Finding **9 is resolved for tested GlobalAlloc layouts**: actual payload alignment, prefix/suffix splitting and bidirectional free-block coalescing, with alignment through 4096, fragmentation, exhaustion, zeroed allocation and realloc tests. **Extended x87/XMM/MXCSR and FS/GS state isolation is implemented for the supported FXSAVE/SSE2 BSP runtime**. AVX/XSAVE/FSGSBASE remain disabled; kernel code must remain soft-float and TLS-free.

Finding **8 is further addressed** through immediate partial-table rollback, failed thread/PCB binding cleanup, argument-stack preflight, fallible VFS image storage and selected deterministic PMM/heap/PCB/TCB exhaustion tests. Unsupported process/network/wait/futex syscalls now return ENOSYS. nanosleep blocks through the scheduler; syscall kernel execution is timer-preemptible. VFS mutable device borrows are serialized and handle locks release through RAII on early errors. Broader disk geometry/parser/driver latency risks remain.

A CPUID output-register alias bug surfaced under size optimization and disabled SMEP/SMAP detection on CPU max; the corrected intrinsic helper and retained failed evidence are described in M14. Bootstrap heap reservation failure now fails explicitly. These fixes do not certify all kernel OOM paths, syscall semantics, SIMD/TLS kernel use, filesystem consistency or SMP. All ten final BIOS/UEFI/default/max/±SATA/reboot configurations pass; 15 expected child faults are contained per boot, accounting returns to baseline and raw disk hashes remain unchanged. Separate low-memory boot fails explicitly as expected. Final PASS/FAIL/SKIP evidence resides in `milestone14-artifacts/`; historical findings below retain their original line numbers and pre-fix behavior.

## Milestone 13 status update (2026-10-08)

[MILESTONE_13.md](MILESTONE_13.md) supersedes the earlier milestone status for userspace memory. Findings **1 and 4 are resolved for the implemented single-CPU memory boundary**: private PML4 slot 1, explicit frame/table ownership, supervisor-only borrowed kernel roots, checked per-page copy permissions, locked copies through owned physical aliases, and ownership-constrained mmap/mprotect/munmap. Huge entries are rejected before following pointers. User faults retire the offending child and preserve root/idle. CR0.WP is enabled; NX is required; SMEP/SMAP are enabled when advertised. Finding **8 is further addressed** by owned-frame/table teardown and immediate empty-table pruning; exhaustive OOM injection remains unverified.

Ten BIOS/UEFI configurations (default/max CPU, with/without disposable SATA, repeated SATA boots) passed the M12 regression and M13 isolation checks. Each recovered from 13 deliberate Ring 3 faults, then executed both original embedded programs and interactive shell commands. Full writable SATA image hashes remained unchanged. Evidence: `milestone13-artifacts/results.json`, `security-results.json`, serial logs, CPU/PIC states, GDB samples and screenshots.

**This is not a general secure-userspace certification.** Extended CPU/TLS state, allocator alignment (finding 9), broader executable/filesystem/driver validation (finding 10 and related risks), syscall denial of service, SMP and exhaustive failure paths remain outside this fix. Historical audit findings and line numbers below refer to the original snapshot; M12 and M13 reports describe subsequent changes.

## Milestone 12 status update (2026-10-08)

The initial audit below describes the **pre-fix snapshot**; its line numbers and captures remain historical evidence. [MILESTONE_12.md](MILESTONE_12.md) documents the current implementation and reproduction. The safe default now reaches an interactive shell on BIOS/UEFI with and without disposable SATA. Both trusted embedded child programs exit 0; root/idle survive; real timer wakeup/preemption and frame reclamation tests pass. Keyboard `help` input is verified in screenshots, CPU samples and COM1 logs. Full raw SATA hashes remain unchanged across repeated cold boots.

Finding status: **2 resolved for normal boot** (destructive tests require explicit disposable-disk feature); **3 resolved** (child boot tests, PID 1/idle protection, deferred dead-context retirement); **5 resolved in the tested single-CPU paths** (atomic cooperative switch and nonrecursive sleeper wakeup); **6 resolved for current boot paths** (bootstrap/kernel/driver reservation and PMM IRQ protection); **7 resolved** (syscall/fresh kernel-thread/UEFI entry alignment); **8 partially resolved** (owned kernel/high-stack frames reclaimed, safe retirement, early PCB and thread-allocation rollback; exhaustive OOM/mapping ownership still outstanding). The obsolete global stack escape was removed. A new reachable PS/2 duplicate-delivery bug was also corrected. BIOS image-size checks now enforce the loader budget.

**Findings 1 and 4 remain critical and unresolved. Secure userspace is not established.** Findings 9/10, extended CPU/TLS state and broader filesystem/driver/input-validation risks remain. Tests used only trusted embedded executables and a disposable file-backed disk; no physical disk, flash or clean action occurred. New artifacts are in `milestone12-artifacts/`, including six boot/input cases, raw-disk hashes, register/PIC snapshots, display captures and two GDB tick/identity samples. Real hardware, SMP, hostile binaries, prolonged soak and formatted-filesystem crash consistency are unverified.

## Executive assessment

VeyOS builds and boots through substantial hardware initialization on both BIOS and OVMF. It executes actual Ring 3 code and reaches SYSCALL handlers. **It does not reach the interactive shell in the tested snapshot.** All four BIOS/UEFI × no-SATA/SATA tests end in the interrupt-enabled halt loop in `vcl::scheduler::exit_current`, with no panic or exception dump. The VGA/GOP display ending at VDBA is reproduced and is explained by later VCL output going to COM1.

There are critical isolation and disk-safety defects, plus a reproducible process-lifecycle/scheduler failure. Successful compilation and self-test messages do not establish reliable multitasking, secure userspace, restart persistence, or usable shell input.

## Scope, evidence and limitations

Discovery began with AGENTS.md, Makefile and README.md. `audit-artifacts/source-inventory.json` indexes 121 source files (30,767 lines) across bootloader, kernel, loader, userland and tools, with SHA-256 hashes. Crate manifests, Cargo configuration, target specification, linker scripts and toolchains were also examined. Generated binaries, target directories, dependency caches and .git internals were excluded from source review; ELF/build outputs were inspected only as diagnostics. No `kernel/src/src` duplicate tree was found in this snapshot.

Review covered module wiring and initialization, privilege transitions, context switching, memory ownership, syscall copy paths, executable parsing, filesystem/storage paths, interrupt routing, synchronization and hardware drivers. Highest-risk reachable paths received detailed manual review. This is a repository-wide architectural/security audit, not proof that every source line is defect-free. Physical hardware, SMP, long-duration USB operation, power-loss recovery and adversarial executable campaigns were not tested. Findings distinguish observed failures from source-established defects and suggested follow-up tests.

Evidence resides in `audit-artifacts/`: build logs, tool versions, four QEMU command/state JSON files, COM1 logs, guest-error logs, display captures, and a separate GDB capture. Screenshots are `bios.png`, `bios-sata.png`, `uefi.png`, `uefi-sata.png`. Runtime observations are bounded samples, not an exhaustive stress test.

## Verified architecture and dependency map

```text
make all/kernel
  userland/{hello,sched_test}: GCC + start.S + linker.ld -> embedded ELF files
  bootloader/boot.asm: NASM -> 512-byte BIOS sector
  kernel: nightly Rust + core/compiler_builtins/alloc + font8x8
    build.rs -> NASM trampoline.o
    x86_64-veyos.json + linker.ld -> kernel ELF -> objcopy flat kernel
  boot.bin + kernel.bin -> 1.44 MiB raw image

make uefi: nightly Rust core + r-efi -> BOOTX64.EFI
make drivers: tools/mkadrv.py -> demo.adrv metadata container
make iso: kernel + uefi + drivers -> FAT ESP -> El Torito UEFI ISO

BIOS -> INT13 extended reads / A20 / E820 / 32-bit GDT
     -> trampoline: PAE + EFER.LME + CR0.PG -> 64-bit _start(BootInfo)
UEFI -> filesystem ELF read / GOP / memory-map conversion / ExitBootServices
     -> generated low trampoline / CR3 / stack -> _start(BootInfo)

_start -> VGA/GOP -> GDT/TSS/IST -> legacy IDT/PIC -> SSE control bits
       -> PMM -> replacement VMM -> heap -> early RAMFS -> graphics
       -> legacy PCI/xHCI inspection + AHCI/VDFS tests
       -> VFS/tests -> VDBA -> VCL/tests -> keyboard completion -> shell

VDBA -> registry + second PCI stack + ACPI
     -> second IDT + LAPIC/IOAPIC (PIC masked)
     -> HPET/TSC + periodic LAPIC tick -> PS/2 + second xHCI/HID stack
VCL -> MSRs + process/thread tables + scheduler
    -> ELF/private CR3 + user stack -> Ring 3 -> Linux syscall-number adapter
    -> dispatcher -> VFS / console / memory operations / lifecycle
VFS -> active AHCI drive -> VDFS (no wired RAMFS backend)
```

The kernel is monolithic, BSP-only, `no_std`, Rust 2021. There are two PCI, xHCI and interrupt layers; early legacy initialization is subsequently supplemented or replaced by VDBA. `BootInfo` is a 56-byte C layout with a 24-byte E820 entry layout. Kernel entry is at ELF address `0x10150`; BIOS executes the trampoline at `0x10000`. BSS begins at `0x100000`.

PMM covers at most 1 GiB with a bitmap. Initial BIOS paging maps 1 GiB; replacement `paging::init` maps **4 GiB**, not the README's 1 GiB, with supervisor writable/executable 2 MiB pages. MMIO window starts at `0x600000000000`. Global heap is 4 MiB, first-fit, with forward coalescing and IRQ-masking spinlock. Process page tables privately reproduce the low identity map and share other kernel entries; this is not secure isolation as implemented.

GDT includes kernel/user descriptors, 104-byte TSS, RSP0 and a 4 KiB IST1 double-fault stack. User selectors `0x23/0x2b` match STAR configuration. IDTs contain 256 descriptor slots; initial IDT coverage should not be confused with 256 distinct meaningful handlers. The active VDBA IDT installs exceptions and hardware/fallback handlers. APIC timer is nominally 1 kHz, with ten ticks per quantum. Legacy PIC is masked after VDBA APIC bring-up.

### Implemented versus incomplete

| Area | Source/runtime assessment |
|---|---|
| BIOS/UEFI loaders | Both reach kernel and Ring 3 in QEMU; portability and validation defects remain |
| VGA/GOP/serial | Visible bring-up verified; serial continues after the final VGA status |
| GDT/TSS/IST | Implemented and loaded; deliberately faulting IST recovery not tested |
| PMM/VMM/heap | Boot self-tests execute; ownership, permissions and alignment defects below |
| PCI/ACPI/APIC/HPET/TSC/PS2 | Implemented; initialization/tick logs verified; interactive input not verified |
| AHCI/VDFS | IDENTIFY, DMA write/read and format/remount tests pass on disposable SATA image |
| VFS | Paths/handles/permissions and memory-backed self-tests pass; actual backend is SATA VDFS |
| RAMFS | Separate early 16-file/1 KiB implementation; not mounted into VFS |
| ELF/Ring 3/syscalls | Static embedded test actually prints and exits; scheduled sched-test prints/exits |
| Scheduler | Both cooperative and interrupt-frame paths exist; reliable lifecycle/preemption not established |
| Shell/graphics/task dashboard | Implemented command/UI code; not reached in unmodified tested boot |
| xHCI/HID | Two drivers exist; added QEMU xHCI reaches controller-start log; keyboard functionality unverified |
| Linux compatibility | Syscall-number/error translation and limited static ELF execution, not general Linux compatibility |
| Windows/PE | Header/entry parsing and ABI mappings; no complete PE section/import/relocation execution engine |
| fork/clone/execve/wait/futex/network | Several return synthetic success/IDs without required operations |
| Dynamic .adrv execution | Container parser/registry plus fake demo init, not executable driver relocation/loading |
| NVMe/FAT32/SMP | No operational implementation found in the reviewed wiring |

README roadmap/known-limitations are inconsistent with source: TSS, APIC timer, VMM, AHCI, VDFS and Ring 3 have code despite unchecked milestones; claims of usable shell and isolated execution exceed verified behavior.

## Builds and QEMU results

Dependencies were present: NASM, GCC/binutils, rustup nightly/rust-src, QEMU/qemu-img, GDB, xorriso, mtools, dosfstools and `/usr/share/edk2/x64/OVMF.4m.fd`. Exact versions are in `tool-versions.log` (QEMU 11.1.2, NASM 3.02, rustc 1.101 nightly).

| Check | Result and limit |
|---|---|
| `timeout 120 make` | Success, incremental release build; kernel flat binary 565,232 bytes |
| userland prerequisite | Both userland Makefiles executed; existing outputs up to date, not a clean rebuild |
| `timeout 120 make uefi drivers` | Success, incremental; driver already up to date |
| ISO assembly | Success with equivalent non-cleaning recipe in `build-iso.sh`, output under audit-artifacts |
| BIOS, IDE boot/no SATA | Kernel + VDBA + VCL/Ring 3 reached; stopped in exit halt loop |
| BIOS, added ich9-ahci SATA | AHCI write/read, VDFS format/remount and VFS installation logged; same exit loop |
| OVMF ISO/no SATA | Loader/GOP/kernel/Ring 3 reached; same exit loop |
| OVMF ISO/added SATA | Storage tests pass; same exit loop |
| BIOS + qemu-xhci + usb-kbd | 15-second test reaches VDBA xHCI started and VCL exit; HID input not demonstrated |
| GDB diagnostic | Separate BIOS run resolves RIP to `exit_current`; heap and scheduler memory captured |
| shell input/commands | Not tested successfully: normal boot never reaches shell |

Four principal tests ran for about 10 seconds each, then were paused via QMP for register/PIC/display capture and quit. JSON `status=paused` reflects deliberate diagnostic pause, not a guest-requested pause. CPU `HLT=1`, `CPL=0`, `RFLAGS=0x202` are guest state. A preliminary BIOS and xHCI test used 15-second `timeout`; timeout is bounded termination, not a test pass.

Kernel linker warning: `.rodata` address `0x70e38` is not a multiple of required alignment 16. Cargo also emits a future-incompatibility warning for rebuilt core. xorriso warns that the 32 MiB ESP exceeds the 16-bit El Torito load count; OVMF still boots the resulting image.

### Makefile target review

| Target | What it really does / audit handling |
|---|---|
| all | Builds BIOS image; does not include UEFI/ISO/drivers |
| kernel | Forces Rust/objcopy and userland prerequisite each time |
| userland | Two GCC freestanding static ELF projects; run as prerequisite |
| uefi | Separate UEFI build, clears global kernel RUSTFLAGS; executed |
| drivers | Generates fake-init demo container; executed |
| run | Default QEMU PC/IDE, 128 MiB, monitor stdio; headless snapshot equivalent tested |
| run-sata | Adds ich9-ahci and a raw 64 MiB test disk; equivalent tested on separate snapshot image |
| run-uefi | Rebuilds ISO, uses hard-coded OVMF path; equivalent tested |
| run-uefi-sata | ISO + added AHCI disk; equivalent tested |
| debug | `-s -S`, GDB port 1234, CPU initially paused; separate port 12345 used for audit |
| iso | Rebuilds and `rm -rf`s existing isoroot/efi.img; original target not run to honor no destructive cleanup, equivalent recipe used |
| flash | `sudo dd` to DRIVE; inspected only, never executed |
| clean | Deletes build and kernel artifacts, omits UEFI/userland cleanup; inspected only |

## Exact boot flow after VDBA

1. `kernel/src/main.rs:329` calls `vcl::init` immediately after printing VDBA status.
2. `kernel/src/vcl/mod.rs:65` initializes syscall MSRs, creates PID 1, initializes scheduler, runs seven VCL tests, then calls `run_usermode_test` before marking VCL ready.
3. `exec.rs:334` installs the in-memory ELF into **the current PID 1** address space; `run_test_and_catch` saves a global return stack and enters CPL3.
4. The test executes write and exit. `syscall.rs:24` routes exit to `scheduler::exit_current`; `scheduler.rs:409` calls `exit_process(1)`, and `process.rs:227` terminates **all PID 1 threads**, including boot shell/root and idle.
5. Global test stack restoration returns to `exec.rs:404`, which prints a misleading test-pass line even though its root/idle scheduling objects are gone.
6. Embedded hello/sched-test processes are created, then `exec.rs:451` yields. The scheduler can update current identity even when the old TCB lookup returns null, then skip the actual switch (`scheduler.rs:335–356`). Later timer activity can overwrite the selected thread's context with the still-running kernel continuation.
7. In all four captures sched-test prints two messages and exits PID 5. No hello greeting, VCL-ready, negative-test completion, welcome or shell prompt appears.
8. BIOS register capture has RIP `0x672e2`, RSP `0x663b88`, CR3 `0x648000`, CPL0, IF1, HLT1. ELF disassembly identifies `0x672e0: sti; 0x672e1: hlt; 0x672e2: jmp 0x672e0`, inside `exit_current`. GDB independently resolves this symbol. Other principal captures show the same RIP.

**Classification:** initialization continues beyond VDBA, executes user code, then remains in an exit-path halt loop. It is not shell input waiting, and not an observed panic/deadlock/triple-fault. Interrupts remain enabled. Root/idle termination and null-context scheduler handling are source-established causes; exact interleaving varies with timer timing. The sched-test's own success text is not authoritative proof of a correct switch between two live processes.

`Storage: No SATA controller` is expected for default QEMU PC with the configured IDE drive. With the explicit supported `ich9-ahci` device the SATA path runs. Absence of SATA in the default configuration is **not a defect**.

## Prioritized actionable issues

Severity meanings: critical = kernel isolation compromise or automatic disk data destruction; high = boot blocker, memory corruption or major correctness failure; medium = functional/reliability gap; low = misleading documentation/build hygiene. “Source-established” means a concrete code path/invariant, not an executed exploit.

### 1. Critical — syscall user copies accept kernel addresses

**Evidence:** `vcl/memory/mod.rs:17–18,126–137,151–192`: user range starts at `0x10000`, overlapping low kernel text/data/heap/identity mappings. Validation checks only arithmetic range/alignment, no page-table USER/PRESENT/WRITABLE rights or process ownership. Copies then directly dereference at CPL0. `syscall.rs:269` sys_write copies input; output syscalls including read/getrandom/uname use the same abstraction. Captured CR0 lacks WP (`0x80000013`).

**Impact:** a CPL3 caller can request privileged reads of low kernel memory and privileged writes through output syscalls. An unmapped pointer triggers a global kernel halt rather than EFAULT. This defeats the isolation boundary even when CPU supervisor page permissions block direct userspace accesses.

**Reproduction:** source-level: `UserPtr::<u64>::new(0x88788)` is accepted although the address is the current-thread global in this ELF. Follow-up isolated QEMU test: issue write with a supervisor buffer, or getrandom with a writable kernel-data destination; do not treat these exploit tests as already executed.

**Fix:** validate every covered page in the current process, all-level USER and leaf write permissions, and checked length/canonical bounds; forbid kernel/MMIO regions; provide fault-recoverable copy routines returning EFAULT. Add guard-page, cross-page, read-only, supervisor and unmapped tests.

### 2. Critical — normal SATA initialization destroys filesystem contents

**Evidence:** `drivers/ahci.rs:540–543` unconditionally runs AHCI write tests and VDFS tests. `vdfs/tests.rs:132–135` unconditionally formats the detected drive. `drivers/ahci.rs:555–568` writes test sectors. SATA logs explicitly show formatting, namespace creation, write/read and remount.

**Impact:** booting with a supported existing SATA drive overwrites data. Reboot persistence claims are invalid: remount within one boot is not persistence across a boot that reformats the drive. Passing writes do not authorize safe use with real disks.

**Reproduction:** attach a disposable image with existing data using snapshot mode and observe `VDFS Formatting...`; audit did this only with a new scratch disk. Source shows this also happens on existing drives.

**Fix:** normal startup must identify and mount non-destructively. Gate destructive tests behind a dedicated test build/explicit disposable device; formatting belongs to an explicit user operation. Test two boots against a preserved scratch image after fixing this.

### 3. High — boot test kills root/idle and exit cannot switch away from a dead TCB

**Evidence:** exact flow above; `scheduler.rs:110–131` assigns both root and idle to PID1; `exec.rs:369–401` uses current process; `process.rs:227` terminates its threads. `schedule` requires non-null previous context even after `exit_current` removes that TCB (`scheduler.rs:348–356,409–443`). `TEST_RETURN_RSP` is a global test escape, not normal lifecycle management.

**Impact:** observed shell boot blocker. Even a normal process exit can select another TID/PID without performing its switch because the departing TCB is already marked unused.

**Reproduction:** `python3 audit-artifacts/qemu-check.py`; inspect final serial lines, screenshot and RIP. GDB script confirms exit halt loop.

**Fix:** run integration tests in separate child processes; preserve root and permanent idle independently. Add a non-returning switch-away path for dead threads, defer reclamation until off the old stack, and change scheduling identity atomically with the execution context. Require both user greetings/exits plus shell prompt as acceptance criteria.

### 4. Critical — user mapping operations can overwrite supervisor mappings and treat huge pages as tables

**Evidence:** `memory/address_space.rs:129–163` accepts the broad user interval and replaces present supervisor leaf entries. `set_user_page_flags:326–360` and `unmap_user_page:167–212` do not reject huge parent entries or require the leaf to be USER/owned. Low identity maps are supervisor huge pages. Other PML4 entries are copied/shared in `new:36–43`, including low-half MMIO and the VMM self-test's PML4 slot 224, where anonymous mmap starts (`0x700000000000`).

**Impact:** mprotect/munmap of low identity addresses can dereference ordinary physical memory as a page table, corrupt it or free an unrelated frame. Mapping over low kernel virtual addresses can remove kernel code/data mappings in a process CR3. Modifying shared subtrees can leak mappings across processes or affect the kernel. Distinct CR3 values do not establish isolation.

**Reproduction:** source walkthrough of mprotect/munmap at `0x400000` reaches a huge PDE and casts its physical address to `PageTable`. Follow-up scratch QEMU tests must reject kernel/identity/MMIO addresses and confirm different processes cannot see each other's mmap pages. Not executed as a malicious workload during this audit.

**Fix:** separate user VA space from low kernel direct map, clone/share only truly supervisor kernel trees, and enforce VMA ownership and huge-page-aware walking. Reject replacing supervisor entries; maintain private user subtrees and appropriate TLB invalidation.

### 5. High — scheduler re-enables interrupts during incomplete switches and recursively locks on wake

**Evidence:** `scheduler.rs:335–356` updates current IDs, TSS and syscall globals, unlocks with saved IF, then calls assembly switch. `context.rs:103–104` restores IF before all target registers are loaded. `thread.rs:462–476` holds THREAD_LOCK while invoking callback; `scheduler.rs:152–158,176–182` callback calls `wake_thread`, which calls `set_thread_state` and tries THREAD_LOCK again (`scheduler.rs:389–395`).

**Impact:** pending timer IRQ can attribute old execution to a new TID and overwrite its context; an expiring sleeping thread deadlocks on the same non-reentrant lock even on one CPU. The frame path is also not a license to reuse unsafe cooperative paths.

**Reproduction:** first is a source-established switch window; second is a deterministic lock cycle if a live thread reaches its wake tick. Normal boot is already broken, so a live sleep/wake test was not claimed.

**Fix:** keep interrupts masked from selection through completion, restore target IF only in a final return mechanism, and collect wake candidates before releasing THREAD_LOCK then enqueue them. Assert legal thread transitions and scheduler lock order.

### 6. High — live bootstrap stack is allocated as heap memory; PMM lacks IRQ protection

**Evidence:** `trampoline.asm:108` selects RSP `0x500000`; UEFI uses the same top and reserves `0x4f0000..0x500000` in firmware. `pmm.rs:55` reserves only the low 2 MiB plus boot driver. UEFI converts LoaderData to usable E820 memory (`uefi_loader/main.rs:720–725`). GDB shows heap start `0x20c000`, so its 4 MiB range `0x20c000..0x60c000` **contains the active bootstrap stack**. PMM alloc/free functions mutate bitmap/counters without locks; APIC preemption is enabled before later VCL allocations.

**Impact:** larger heap allocations can overwrite live stack frames. Interrupted allocation/free can re-enter unsynchronized allocator state, giving duplicate physical ownership or inconsistent accounting. A blanket low-memory reserve does not protect a stack at 5 MiB.

**Reproduction:** compare captured HEAP_START to the trampoline/loader constants; overlap is verified numerically. Heap-exhaustion/allocator race campaigns were not executed.

**Fix:** reserve linker-defined kernel extent, actual boot stack and boot structures before any PMM allocation; eventually allocate the root stack from PMM and attach it to its TCB. Protect PMM allocation/free with an IRQ-safe ownership lock and distinguish reserved frames from allocatable/freeable frames.

### 7. High — syscall and fresh kernel/UEFI entry stack alignment violates SysV ABI

**Evidence:** `arch/x86_64/mod.rs:110–157`: syscall switches to page-aligned top, pushes 16 qwords (128 bytes), then pushes the seventh Rust argument (8 bytes) and calls without padding. RSP is 8 mod16 before CALL instead of 0. `CpuContext::for_kernel` in `thread.rs:129–155` supplies an aligned top; `context.rs:99–121` pushes target RIP then RET, entering a fresh C function with RSP 0 mod16, rather than 8. `uefi_loader/main.rs:282–301` jumps directly into C `_start` with aligned stack and no synthetic return slot.

**Impact:** generated code can rely on wrong stack alignment. Current soft-float build can mask failures; lack of a crash is not ABI correctness.

**Reproduction:** stack arithmetic/disassembly; add a diagnostic at function entry or stack-aligned local/SIMD workload after repairing lifecycle. These stress tests were not run.

**Fix:** introduce explicit ABI-aware entry stubs. Reserve padding below the stack-passed argument for syscall CALL; seed fresh kernel thread stacks with an exit trampoline/return slot, and give UEFI C entry a call-compatible stack. Preserve argc stack conventions for process `_start` separately.

### 8. High — user page-table teardown and stack ownership leak memory

**Evidence:** `address_space.rs:455–496` frees only PML4[0]/PDPT[0] private user pages. User stack sits in PML4[255]; default mmap in [224], neither traversed. `memory/stack.rs:84–119` allocates kernel stack frames but defines no Drop. `terminate_thread` sets kernel_stack=None as though this released frames. `exit_process` leaves zombies; `reap_zombies` exists but no normal caller was found. Spawn failure paths after create_process lack rollback.

**Impact:** process creation/exit and failed loads leak stacks, frames, table pages and process slots. Eventually allocations or the 64-slot process/thread limits fail. Boot self-tests' teardown-pass line only checks lack of panic, not full resource accounting.

**Reproduction:** source-defined allocation/Drop mismatch; follow-up repeatedly spawn/reap and compare PMM count, including high stack/mmap addresses and induced allocation failures.

**Fix:** owned-frame/page-table tracking across all private user entries, RAII for kernel stacks, a reaper running after switching away, rollback on partial construction, and a baseline-free-frame invariant for lifecycle tests.

### 9. High — global allocator fails requested alignment above 16

**Evidence:** `heap.rs:141–179` rounds data size to requested alignment but always returns `cur+16`. For the first page-aligned free header, an allocation with alignment64 returns a pointer16 mod64. Existing self-tests cover only alignment16.

**Impact:** violates GlobalAlloc contract and permits undefined behavior for over-aligned types. Current successful allocations do not prove correctness for Rust Layout in general.

**Reproduction:** on an otherwise empty heap call `alloc(Layout::from_size_align(64,64))`; arithmetic shows the defect. No source test was inserted during this audit.

**Fix:** align the payload address and support prefix splitting/back-pointer metadata, or return null for alignments the allocator cannot support. Test multiple alignments after fragmentation and verify deallocation/coalescing.

### 10. High — loader input validation and UEFI allocation failures are unsafe

**Evidence:** `uefi_loader/main.rs:430–517` checks ELF magic but dereferences unchecked header/program-table offsets, uses unchecked segment arithmetic and does not require filesz<=memsz. On fixed-address allocation failure it logs and proceeds to zero/copy into unowned physical memory. At `:626–637` it ignores page-table, stack and trampoline allocation statuses. Kernel ELF loader `vcl/loader/elf.rs:188–225` uses wrapping/unchecked vaddr+memsz arithmetic, does not establish executable entry containment, and accepts ET_DYN without relocation/interpreter execution. PE parser `loader/pe.rs:34–56` allows exactly lfanew+24 bytes then reads +24/+25; entry parsing later reads through +55.

**Impact:** malformed kernel ELF can corrupt loader/firmware memory or read beyond its buffer; failed reservations are not safe permission to overwrite memory. Malformed user images can cause global panic/fault or resource exhaustion. Header probing is not executable compatibility.

**Reproduction:** parser boundary cases: truncate ELF below64 bytes in the UEFI loader; truncate PE at lfanew+24; ELF end-address wrap; failed fixed-address allocation. These malformed-image boots were not performed.

**Fix:** checked byte-slice parsing, explicit width/class/machine/type validation, overflow-safe ranges, filesz<=memsz, entry in executable mapped segment, segment overlap rules, rollback and allocation failure as fatal. Reject unsupported dynamic/TLS/interpreter requirements until implemented.

## Additional findings and reliability gaps

### High — extended CPU state and TLS are not context-switched

`context.rs` and `thread::CpuContext` contain only GPR/control state; neither switch path saves x87/MMX/XMM/MXCSR or FS/GS bases. `syscall.rs:151–176` accepts raw ARCH_SET_FS/GS values and writes MSRs without canonical validation or per-thread storage. Noncanonical values can #GP in kernel; bases also persist across threads. Soft-float kernel target and userland `-mno-sse/-mno-mmx` reduce exposure for current examples, but userspace may still execute x87/SSE. `enable_sse` sets OSFXSR/OSXMMEXCPT, **not OSXSAVE/XCR0**, so the VGA “SSE / AVX enabled” label overclaims AVX.

Fix: explicitly define supported user CPU features, initialize/save/restore supported state with FXSAVE/FXRSTOR or feature-gated XSAVE, validate and switch TLS bases, and test alternating stateful workloads. These FPU/TLS workloads were not executed.

### High — interrupt entry leaves user DF set

Active VDBA exception/IRQ wrappers (`vdba/interrupts/idt.rs:173,383,410,438,464`) do not CLD before Rust calls. CPL3 can execute STD then be interrupted; hardware interrupt gates clear IF, not DF. Syscall SFMASK clears DF for the syscall path, but does not solve interrupts. SysV callees assume DF clear. Fix CLD after saving hardware state and before Rust, with IRET restoring the saved user flags. A STD/IRQ workload remains to be tested.

### High — VFS/device serialization and typed disk parsing are incomplete

`vfs/mod.rs:68–82` repeatedly obtains `&'static mut` active SATA drive, mounts and syncs it without a encompassing filesystem/device lock. AHCI has shared command slot0/bounce buffer. With real kernel preemption, two VFS operations can alias mutable access and overwrite DMA commands/metadata. VFS_LOCK protects portions of handle operations, not every filesystem transaction.

`vdfs/mod.rs:256,341` casts alignment-1 byte buffers to alignment-8 typed structures using aligned reads. An incidental aligned stack placement is not an API alignment guarantee. Superblock validation (`superblock.rs:99–126`) omits complete bitmap/inode geometry/capacity/non-overlap checks; inode validation (`object.rs:122`) checks CRC but not extent/device bounds. Checksums do not make malformed geometry safe.

Fix a single owned mount/device instance with serialization, explicit unaligned/endian disk decoding, and complete geometry/extent validation against device size. Run concurrent file operations and corrupted-image cases only on snapshots. No concurrent disk stress was performed.

### Medium — persistence has no cache flush guarantee or transaction model

AHCI does not override `BlockDevice::flush` (`block.rs:40` returns Ok without hardware action). VDFS metadata writes are separate operations; immediate writes are not an atomic filesystem transaction. Unmount/remount in one QEMU instance does not demonstrate power-loss durability. Fix ATA flush handling, error propagation, recovery protocol/journal or explicitly limited consistency model, and crash/restart fault-injection tests.

### Medium — no-SATA VFS reports initialized without a backend

`vfs/mod.rs:39–53` reports root mount vdfs even without a drive; `with_fs:73–75` returns NotMounted. Early RAMFS is separate. `exec::install_userland_binaries:299–329` ignores mkdir/write errors and may report installed even after failed write. In no-SATA logs no installed messages appear; spawning then loads embedded bytes directly, not `/bin` from VFS. Fix mount status reflecting actual backend, a RAMFS VFS adapter, and checked install results. Test `/bin` stat/read/exec after normal shell boot.

### Medium — multiple USB/input stacks are not integrated with shell

Early `drivers::init` inspects legacy xHCI; VDBA later independently resets/owns that controller. Shell `shell.rs:14–15` polls legacy keyboard/USB, while VDBA HID emits `input::push_event` and is driven by `input::poll_input`; shell does not consume that unified queue. PS/2 IRQ calls both raw-event enqueue and legacy handle_scancode, and polling can decode the same key again. Legacy queue globals (`keyboard.rs:238–266`) have no synchronization across IRQ/poll producers. Fix one controller owner and one event-consumption path, then verify keypress, release, modifiers, repeats and mouse routing.

VDBA xHCI init selects the first USB class/subclass then checks prog_if (`usb/xhci/mod.rs:268`), potentially missing xHCI behind an earlier EHCI/UHCI. Control-transfer path allocates a frame (`:970`) without release, uses endpoint enqueue wrap without a corresponding producer-cycle update in that path, and recognizes transfer completion without matching requested slot/endpoint/TRB. Test long-run rings/hotplug; controller-start logging alone is insufficient.

### Medium — syscall placeholders claim success for work not performed

`vcl/syscall.rs:91–146,190–205,630–725`: fork/clone allocate IDs, exec/execve stat only, wait fabricates status/PID, futex returns immediately, network sends discard copied bytes. VCL time (`time.rs:63–75`) assumes 2 GHz and returns the same TSC-derived clock for realtime and CPU clocks despite calibrated VDBA clocks. nanosleep busy-waits in syscall with interrupts masked; long sleeps can monopolize the CPU. gettimeofday writes a timespec-style nanosecond field instead of timeval microseconds.

Fix return ENOSYS for unavailable semantics, connect clocks to the selected clocksource, implement blocking sleeps/waits, and only publish success once operations have occurred.

### Medium — BIOS loader capacity (resolved by M19.2-A.1, bounded limitations remain)

The previous 512-byte stage 1 read only 9 × 128 sectors (589,824 bytes) to physical `0x10000`, ending at the `0xA0000` conventional-memory boundary; the current flat image left 1,392 bytes of nominal headroom. M19.2-A.1 replaces that path with a 32-sector stage-2 at `0x8000`, metadata-described kernel at LBA 33, EDD bounce transfers bounded to 127 sectors within a 64 KiB window, and protected-mode copies to E820-validated RAM at `0x100000`. Stage 2 rejects unsupported size/base/entry, truncated disk extents, bad checksums and unusable ranges. A 16 MiB image was actually loaded, checksum-verified and booted to the shell in QEMU. The on-disk image checksum is an additive integrity check, not cryptographic authentication. Firmware with fragmented E820 ranges that do not individually contain the requested ranges is rejected conservatively. See `docs/boot/BIOS_LOADER_LAYOUT.md` and `MILESTONE_19_2_A1.md`.

### Low — status and build/documentation drift

VDBA ignores initialization Results (`vdba/mod.rs:91–110`) and eventually reports ready; PMM status is printed ready regardless of actual memory-map success. README mixes implemented and obsolete roadmap items. Floating nightly affects repeatability. Clean omits UEFI/userland outputs. `.rodata ALIGN(8)` contradicts16-byte input alignment. Fix status aggregation, accurate capability labels, pinned toolchains and complete explicit cleanup recipes (cleanup was not run here).

## Context-switch ABI review: context.rs

`switch_context` is a **naked SysV C-call switch**, not an interrupt-entry snapshot. The call supplies prev/next in RDI/RSI; storing these argument values in the RDI/RSI slots is not inherently a register-preservation bug. Cooperative callers may lose caller-saved RAX/RCX/RDX/RSI/RDI/R8–R11. SysV RBX/RBP/R12–R15 are saved/restored; saved RIP `[rsp]` and RSP `[rsp+8]` represent continuation after return. Context offsets match the repr(C)168-byte structure. Saving extra caller-saved registers does not make this a complete interrupted userspace snapshot.

For preemption, active LAPIC entry saves all15 GPRs in an order matching `InterruptFrame`; hardware supplies the five64-bit frame fields. 64-bit hardware aligns RSP16, pushes40 bytes and the stub pushes120 bytes, giving16-byte alignment before its Rust call. Therefore **do not report its lack of an explicit AND RSP as an alignment defect**. Other IRQ stubs align dynamically and rely on Rust preserving callee-saved GPRs; that is reasonable for this target, subject to DF/extended-state concerns.

The Ring3 switch builds an IRET frame on the current kernel stack; the Ring0 branch uses RET after changing RSP. These mechanisms require both roots to map old/new kernel stacks and context pointers, valid selectors/canonical targets, and no interrupt during inconsistent transition. Current scheduler violates the atomicity requirements. Fresh Ring0 stack construction is ABI-invalid as described in issue7. FPU/TLS state is missing, CR3 roots can contain overwritten/shared mappings, and dead-thread switches cannot rely on a freed/unused previous context. `CS !=0x08` assumes every other selector is valid user mode; make this an enforced invariant rather than an implicit convention.

Userland GCC flags do not disable the128-byte red zone; interrupts from Ring3 use TSS kernel stacks, so **that alone is not a defect**. The kernel target does disable the red zone. Future kernel-like execution of these user binaries must preserve that distinction.

Architecture reference basis: [x86-64 psABI](https://gitlab.com/x86-psABIs/x86-64-ABI/-/blob/master/x86-64-ABI/low-level-sys-info.tex) for C register/stack rules; [Intel SDM](https://www.intel.com/content/www/us/en/developer/articles/technical/intel-sdm.html) for interrupt frames, paging, control registers and privilege transitions. Findings above are derived from repository code and captured guest state, not documentation claims.

## Recommended milestone roadmap

**Next milestone: reliable boot-to-shell with two isolated child processes completing.** Scope it around ownership and lifecycle, not another driver.

1. Remove destructive disk tests from normal boot; isolate integration tests from PID1. Keep root/idle permanently valid. Repair dead-thread switch-away and interrupt atomicity. Reserve boot stack and fix C entry stack alignment.
2. Acceptance: BIOS/UEFI, no-SATA/SATA, print hello and sched-test, collect both real exits, reach VCL-ready/welcome/prompt, and accept `help`, `status`, file read/write and repeated process spawn without stalls. Assert actual context-switch/tick counts rather than trusting a printed claim.
3. Before accepting untrusted user programs, fix page ownership/copy validation/huge-page walking, fault containment, allocator alignment and TLS/FPU state. Require supervisor-read/write, unmapped buffer, malformed ELF and allocation-failure tests to fail locally without halting kernel.
4. Add resource accounting/reaping and full user-tree teardown. Require1000 spawn/exit/sleep cycles with bounded PMM/heap/process/thread counts and preserved root shell.
5. Storage milestone: single serialized mount/device owner, validated metadata, real flush and reboot/crash durability. Only then call VDFS persistent storage.
6. Input milestone: consolidate xHCI/PS2 owners and use unified events; prove keyboard interaction and ring wrap under sustained input. Extend libc/PE/network semantics only after these foundations are stable.

## Reproduction commands

Run from the repository root. Never substitute a physical disk path for any file below.

```bash
# Compile (incremental), preserving source and existing artifacts.
timeout 120 make
timeout 120 make uefi drivers

# Non-cleaning equivalent ISO recipe in its own diagnostic directory.
bash audit-artifacts/build-iso.sh

# Four bounded boots, snapshot writes, QMP state and display captures.
python3 audit-artifacts/qemu-check.py

# Independent GDB symbol/state capture on local port12345.
python3 audit-artifacts/gdb-check.py

# Added xHCI hardware;124 exit means timeout, not success.
timeout 15 qemu-system-x86_64 \
  -drive format=raw,file=build/veyos.img,snapshot=on -m 128M \
  -device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0 \
  -display none -monitor none \
  -serial file:audit-artifacts/bios-xhci-serial.log -no-reboot -no-shutdown

# Inspect evidence and map the observed BIOS RIP for this exact build.
tail -35 audit-artifacts/bios-serial.log
cat audit-artifacts/bios-state.json
objdump -d --start-address=0x672cf --stop-address=0x672e4 \
  kernel/target/x86_64-veyos/release/veyos-kernel
readelf -l kernel/target/x86_64-veyos/release/veyos-kernel
stat -c '%s' build/kernel.bin
```

Diagnostic scripts use audit-only disk/ISO outputs, snapshot mode,10-second observation windows, socket timeouts and bounded process termination. Re-running overwrites their diagnostic outputs; preserve copies if comparing builds. Addresses are specific to the current ELF and must be re-resolved after changes. No shell-success, hello execution, hardware disk durability or secure userspace result is claimed by this audit.

## Graphics G0 update (2026-10-25)

Implemented and exercised a native software framebuffer console on UEFI GOP while retaining the BIOS VGA text fallback. The UEFI loader now validates and selects GOP modes (preferring 1280×720), carries framebuffer aperture size through the BootInfo ABI, and reports the selected format. The kernel maps the aperture through the existing MMIO mapping path, uses checked pitch/size/layout handling, and renders through clipped RGBX/BGRX raster primitives. An optional dirty-rectangle shadow buffer falls back to volatile direct rendering. The shell-facing `Vga` interface remains intact; text rendering adds wrapping, scrolling, CR/LF, backspace and tab handling. Serial output remains active.

Verified in QEMU: OVMF selected 1280×720 BGRX, stride 1280, base 0x80000000, 3,686,400-byte aperture; the graphical console reached the interactive shell and accepted QMP keyboard input. BIOS has no VBE mode setup or framebuffer handoff in `bootloader/boot.asm`/`kernel/src/trampoline.asm`; it booted with the VGA fallback. Seven host raster tests passed, both in-kernel graphics self-test groups passed, and the established 16-configuration M15 regression matrix passed. Evidence and limitations are in `GRAPHICS_G0.md` and `graphics-g0-artifacts/`.

G0 limitations after G0.1: BIOS VBE, forced UEFI no-GOP testing, physical RGBX GOP mode, and alternate real firmware geometries remain unverified; font is ASCII-only; there is no vsync. G0.1 adds an IRQ-masked atomic try-lock for BSP console writers. Contended/reentrant diagnostic writes may skip framebuffer output and remain available over serial; SMP console stress is not claimed. G0 does not alter the previously documented VDFS guarantees or resolve unrelated M12–M16 findings. See `graphics-g0-artifacts/results.json` and `graphics-g0.1-artifacts/results.json` for their respective PASS/FAIL/SKIP records.

## Graphics G0.1 update (2026-10-25)

Polished the GOP text console with a 12×24 scaled ASCII bitmap font, configurable padding/cell spacing/line height, and a minimal VeyOS/version/x86_64/UEFI GOP header. A fixed-size ANSI CSI parser handles split sequences, rejects malformed/private sequences without leaking escape bytes, and supports 16-color SGR foreground/background, bold/inverse, cursor movement, and line/screen erase. Cursor underline pixels are saved/restored around output and movement. BIOS fallback positions the VGA CRT hardware text cursor. Scroll is confined to the terminal viewport, preserving the header; normal output redraws only a cell or cursor area. Console updates are allocation-free and protected by a local-interrupt-masked atomic try-lock. BIOS retains the established 80×25 VGA fallback and original VGA color attribute mapping. Serial remains independent; startup status is rendered in the framebuffer and the full `serial_write` stream remains on COM1.

Verification on the final binary: BIOS and UEFI builds, UEFI ISO, 7/7 raster host tests, 4/4 ANSI parser host tests, both BIOS VGA and OVMF GOP shell smoke tests, and the established 16/16 M12–M16 QEMU regression matrix passed. OVMF selected 1280×720 BGRX with stride 1280. QMP screenshots capture boot status, shell output/scrolling, and the cleared prompt; the BIOS fallback screenshot shows the hardware cursor. The test run used QEMU snapshot mode for BIOS and a disposable SATA sentinel image whose hash remained unchanged. Evidence is in `GRAPHICS_G0_1.md` and `graphics-g0.1-artifacts/`.

Remaining G0.1 limits: OVMF exposed only BGRX 1280×720, so alternate real GOP formats/geometries and forced no-GOP UEFI remain untested. BIOS has no VBE handoff. Unsupported Unicode becomes `?`; CSI support is intentionally partial; full serial output is not mirrored into the framebuffer; no vsync/SMP writer stress is claimed. Recommended next: a bounded log ring drained outside interrupt context, firmware geometry tests, and SMP-safe console ownership when SMP is introduced. No compositor or GPU acceleration was added.

## Graphics G1 — VirtIO-GPU 2D (2026-10-25)

G1 adds a modern VirtIO PCI GPU backend (`1af4:1050`) with the `VIRTIO_F_VERSION_1` feature, split control queue 0, bounded polling, and a single B8G8R8X8 2D resource. The software console continues drawing into CPU-visible memory; dirty rectangles are submitted with TRANSFER_TO_HOST_2D and RESOURCE_FLUSH after the console lock is released. QEMU BIOS and OVMF UEFI both presented the active 1280×720 scanout and reached the shell. Missing-device BIOS retained VGA text; missing-device UEFI retained GOP. A guest reset recreated GPU resources and returned to the prompt.

The first BIOS GPU attempt faulted while writing PCI common configuration: BIOS had EFER.NXE clear but the MMIO mapper requested NX PTEs. The boot path now checks CPUID NX and enables EFER.NXE before device mappings, with NX omitted when unsupported. Rebuilt BIOS GPU boot and both firmware paths passed afterwards.

Evidence and caveats are in `GRAPHICS_G1.md` and `graphics-g1-artifacts/`. Support is deliberately limited to the modern PCI transport, coherent x86 DMA, one control queue, one scanout/resource, and polling. This is CPU software rendering with host display presentation, not GPU-accelerated rasterization. Legacy VirtIO, interrupts, IOMMU/noncoherent DMA, alternate formats, injected device failures, and orderly guest shutdown resource teardown remain unverified or unsupported. Existing GOP/VGA and graphics regressions are retained.

## Graphics G2 update (2026-11-15)

G2 introduces a `ControlTransport` boundary shared by the hardware queue and a deterministic host mock. Commands use bounded polling, validate completion head/length/type, map GPU response errors, and reset before uncertain queue/DMA ownership can be released. An acknowledged reset transitions the backend to disabled; an unacknowledged reset quarantines the channel and intentionally retains pinned device-visible pages. The mock covers delayed/dropped, queue-full, stale, malformed/truncated, device-failed, and reset-ack/reset-timeout paths.

The driver now validates the VirtIO device-config capability and supports one explicit `gfxrefresh` poll for display events. Mode classification checks enabled display info, scanout count and bounds. New surfaces are allocated before resource replacement, and the old backing allocation remains pinned until the console confirms the surface handoff. Invalid/disabled modes select GOP or BIOS VGA fallback. Presentation failures request fallback through an atomic flag consumed by the shell loop outside GPU and console locks. Runtime event-driven/hotplug reconfiguration has not been exercised on QEMU; no automatic hotplug claim is made. Dirty updates are clipped and coalesced, with a full-frame promotion at a 75% bounding-box threshold.

G2 adds `gfxbench`, which is bounded and uses calibrated TSC frequency after VDBA timer initialization. Latest BIOS QEMU sample means were 379 µs full-frame, 25 µs 32×32 region, and 17 µs GET_DISPLAY_INFO; UEFI means were 445 µs, 25 µs, and 13 µs respectively. These are host-scheduler-dependent QEMU observations, not FPS, CPU utilization, or physical GPU performance. Final G2 build and smoke passed; the 16-configuration M12–M16 matrix passed and its disposable SATA sentinel hashes were unchanged. Host tests passed 7 raster, 4 ANSI, and 14 VirtIO transport/protocol assertions. Overall G2 artifacts record 47 PASS, 0 FAIL, and 5 SKIP. Runtime QEMU config-event/mode mutation, hardware reset-timeout injection, driver allocation-failure injection, IOMMU/noncoherent DMA, and CPU/scroll timing remain SKIP. Verification details, screenshots, results and remaining limitations are in `GRAPHICS_G2.md` and `graphics-g2-artifacts/`; this does not imply production readiness or resolve pre-existing userspace security findings.

## Graphics G3 status (2026-11-15)

G3 is **PARTIAL**. The manual display reconfiguration path now prepares a second GPU resource/backing, switches and presents it before retiring the previous resource, and pins the previous frame until console handoff. A generation-tagged atomic completion latch has host tests for completion-before-wait and stale/spurious/lost notification scenarios. The production queue remains bounded polling; no MSI-X/MSI/INTx routing, GPU interrupt handler, device ISR acknowledgement, scheduler wakeup, or runtime resize injection is implemented or claimed. QEMU BIOS/UEFI VirtIO and fallback smoke and the M12–M16 matrix are recorded in `graphics-g3-artifacts/`. DMA remains contiguous, identity-mapped, x86 coherent-only, without IOMMU or scatter/gather support. See `GRAPHICS_G3.md` and machine-readable results for test status.

## Graphics G3.1 status (2026-11-15)

G3.1 is **PASS for the tested single-vCPU QEMU modern VirtIO-GPU MSI-X path**. PCI capability parsing locates the MSI-X table; vector `0x41` routes to xAPIC destination 0 and is enabled only after handler/queue state is published. The production ISR acknowledges VirtIO ISR status, validates one used-ring completion, signals a generation-tagged latch and enqueues a blocked waiter. A new scheduler counter reports successful Blocked-to-Ready transitions; post-command diagnostics confirm the waiting task resumed. BIOS and UEFI runs observed 1,482 IRQ completions/wakeups/resumes each; forced polling also completed requests. Four backend/firmware smoke cases passed, including QMP system reset and fresh shell/GPU initialization. The 16-configuration M12–M16 regression passed, and the disposable SATA sentinel image hash remained unchanged. Evidence and limitations are in `GRAPHICS_G3_1.md` and `graphics-g3.1-artifacts/`.

Remaining limits: MSI-X routing is currently xAPIC, single-vCPU and QEMU-verified; there is no MSI/INTx fallback path, generalized APIC vector allocator, or SMP routing. Actual in-flight lost-interrupt/reset/DMA fault injection was not performed. DMA remains contiguous, identity mapped and coherent-x86 only, without IOMMU or scatter/gather. A custom-target `cargo test` command cannot presently build host tests because it attempts to link a duplicate `core` lang item; direct host `rustc --test` protocol tests passed. Do not infer broad hardware support from this QEMU result. See `GRAPHICS_G3_1.md`.

## VDFS M18 status (2026-11-15)

M18 adds an explicit VDFS v2 format with a 64-block bounded redo journal while retaining V1's layout and mount semantics. The on-disk map is block 1 superblock, 2–3 bitmap, 4–35 inode table, 36–99 journal, and data from 100. V2 commits use journal-body flush, checksummed/duplicated commit block plus flush, home writes plus flush, and an alternating checkpoint plus flush. Recovery validates before replay and is idempotent for the tested fault model. The formatter refuses a nonzero disk; it does not migrate V1. A V2 operation stages at most 30 unique full blocks (120 KiB), including user data.

Host evidence: 18/18 actual-module tests and 6/6 read-only checker tests pass, including durable image reopen, all modeled transaction storage-operation cuts, torn/corrupt log detection, repeated/interrupted replay, and blank-only format refusal. QEMU BIOS seed→UEFI verify and UEFI seed→BIOS verify passed on new disposable 64 MiB images; the host checker reports clean V2 images and exact expected file hashes. A separate BIOS QEMU was SIGKILLed after the durable commit flush and before home writes; UEFI observed journal replay, completed the M16 persistence probe, and the read-only checker verified the exact crash-probe file. V1 image `milestone16-artifacts/persist-e2e-final.img` remains checker-clean. Evidence is under `milestone18-artifacts/` and details are in `MILESTONE_18.md` / `docs/vdfs/JOURNAL_DESIGN.md`.

M18 is **PASS_WITH_LIMITATIONS** for the implemented protocol and recorded test model. The 16-configuration M12–M16 matrix passed on the M18 diagnostic build; all cases kept the 64 MiB disposable sentinel image hash unchanged (`e4a086fd9edf1890b075a67fa583b1c5f029fa6366e311529392acaafa91f748`). The full report and artifacts are in `MILESTONE_18.md` and `milestone18-artifacts/`. Durability is conditional on `BlockDevice::flush` truthfully ordering and persisting writes; QEMU tests are not physical power-cut qualification. V1 remains non-journaled, transaction size is bounded, and no V1 migration, general atomic rename, or unlimited data journaling is implemented. Never treat the explicit V2 formatter as safe for existing media.

## M19.0 x86_64 SMP bootstrap (2026-11-15)

M19.0 adds ACPI RSDP handoff from UEFI and bounded RSDP/MADT validation, including MADT local xAPIC and x2APIC processor records. The kernel uses xAPIC INIT/deassert/two-SIPI startup only. A low-memory trampoline at physical 0x8000 (vector 8) loads the active kernel CR3, preserves the validated NXE policy, enters long mode, and jumps to a dedicated AP Rust entry. The BSP allocates each AP a separate stack and GDT/TSS; APs load the shared immutable IDT and initialize their local xAPIC and baseline SSE/FPU state before release-publishing PARKED. AP stacks remain allocated after startup timeout because a late AP could still own them. `cpuinfo` reports topology and scheduler count (one).

Actual bounded QEMU TCG evidence: BIOS and OVMF UEFI each booted at 1, 2 and 4 vCPUs; all APs in the 2/4 cases emitted the Rust long-mode entry marker, completed local architectural initialization and were acknowledged parked. BIOS and UEFI 2-vCPU QMP resets each rebooted and returned to a shell with the AP restarted. Serial and QMP logs are under `milestone19.0-artifacts/serial/`; machine results are `milestone19.0-artifacts/regression-matrix.json`. Nine M19 ACPI/layout host tests, 19 M18 VDFS host tests and six checker tests pass. The established 16-case M12–M16 BIOS/UEFI/SATA/CPU/fixture matrix passed on the M19 build using private artifacts and a disposable SATA sentinel; every case passed, and the SATA hashes were unchanged. Results are nested in `milestone19.0-artifacts/regression-matrix.json` (logs/state under `m12-m16-regression/`).

M19.0 is **PASS_WITH_LIMITATIONS**. Multicore scheduling is disabled. APs halt with interrupts masked and cannot access shared kernel services. No AP-startup timeout fault injection, firmware corruption QEMU injection, SMP shared-service stress, TLB shootdown, hotplug, x2APIC mode, or hardware beyond QEMU xAPIC was verified. The M18 QEMU abrupt-stop replay was not rerun in M19; M18 durable-image/journal host tests were rerun, while the historical M18 abrupt QEMU evidence remains untouched. Formatting checks on the kernel and UEFI crates still fail due repository formatting differences; no unrelated workspace reformat was applied. See `MILESTONE_19_0.md` and `milestone19.0-artifacts/` for PASS/FAIL/SKIP status and reproduction commands.

## M19.1 update — pinned kernel-worker scheduling

M19.1 adds an isolated per-CPU run-queue scheduler and bounded kernel-worker validation path. In QEMU TCG, BIOS and UEFI booted with 1/2/4 vCPUs; `smptest` demonstrated pinned worker execution on APs, nonzero cross-CPU overlap, timer preemption, a reschedule-IPI wakeup, atomic/locked shared state, queue-full handling and worker reaping. Full evidence and limitations are in `MILESTONE_19_1.md` and `milestone19.1-artifacts/`.

This is not general SMP safety. VCL/userspace scheduling, VFS/VDFS mutation, AHCI, global memory services, page-table changes and VirtIO-GPU remain BSP-only; AP workloads are restricted to the M19.1 kernel-worker test path. There is no migration or TLB shootdown. The M18 abrupt-stop journal replay was rerun using private disposable copies and passed. Full M12–M16/M17 historical regression matrices were not rerun and remain unverified for this milestone. Repository-wide formatting checks still fail on pre-existing diffs and were not mass-fixed.

## M19.2 audit update (2026-11-29)

The M19.1 prerequisite was independently rerun. The initial copied M19.1 media intermittently faulted in UEFI 4-vCPU `smptest`: two APs reported #UD at RIP `0x53a`, followed by a worker-test timeout. Audit traced a context-switch interrupt window in `kernel/src/smp/scheduler/mod.rs`: dispatch published `current=next`, restored IF while still on the previous stack, then called the stack-switch assembly. A local timer could therefore save the old stack as the next task's saved stack. The fix releases the scheduler lock while keeping IF clear through the assembly stack switch; a resumed context restores its saved IF after returning from the switch. A fresh task enables interrupts in its trampoline after entry.

The fixed kernel was built to an isolated Cargo target and run on private media. M19.1's TCG matrix passed 12/12, the BIOS/UEFI KVM 2/4-vCPU subset passed 4/4, and UEFI 4-vCPU TCG worker runs passed 10/10. M18's abrupt durable-commit/replay check also passed on a separate disposable 64 MiB image with exact probe hash and clean host check.

M19.2 userspace SMP remains **not implemented**. The VCL scheduler/current PID/TID are global (`kernel/src/vcl/scheduler.rs`, `process.rs`, `thread.rs`); syscall entry has global user-RSP/kernel-RSP scratch (`kernel/src/vcl/arch/x86_64/mod.rs`); address spaces have no active CPU references/generation and only local TLB invalidation (`kernel/src/vcl/memory/address_space.rs`, `paging.rs`). No production TLB shootdown vector/request/ack path exists. User processes remain BSP-only, and remote frame reclamation is not safe. No AP ring-3 tests were attempted. See `MILESTONE_19_2.md`, `docs/arch/MULTICORE_READINESS.md`, and `milestone19.2-artifacts/` for evidence and exact limitations.

## M19.2-A update (2026-11-29)

The single global VCL current PID/TID and syscall-entry stack/scratch slots were replaced with per-logical-CPU execution state. PID/TID allocation and globally locked process/thread tables remain shared. `kernel/src/vcl/scheduler.rs` rejects non-BSP scheduling; the root thread explicitly borrows the PMM-reserved bootstrap stack, while runnable VCL tasks require owned kernel stacks. TSS.RSP0 is set by logical CPU. SYSCALL uses `swapgs` and a compile-time checked CPU-local layout; FXSAVE, FS and user GS state are preserved according to the active GS-base invariant. AVX/FSGSBASE remain disabled.

Final M19.2-A QEMU matrices passed 12/12 TCG and 12/12 KVM cases across BIOS/UEFI and 1/2/4 vCPUs, with additional SMP-off, GPU, SATA sentinel and QMP reset cases. Existing VCL ring-3 syscall tests and M19.1 kernel-worker `smptest` ran on the BSP/worker path; no user process ran on an AP. An initial UEFI run exposed a timer-interleaving race because SMP `CPU_COUNT` was published before APIC-ID entries; publication now occurs only after topology records are initialized. Host tests cover the publication contract and CPU-local/task-switch/syscall-stack invariants. M17/M18 host suites pass 19/19 with checker 6/6; the stored M18 BIOS-abrupt-stop→UEFI-replay result remains clean with its exact probe checksum.

M19.2-A is **PASS for the scoped per-CPU VCL context infrastructure, with limitations**. Userspace SMP, active-address-space tracking, cross-CPU TLB shootdown, remote acknowledgement, safe page-frame reclamation, and unrestricted AP kernel-service access remain incomplete. No full M12–M16 matrix or new M18 abrupt-stop guest test was run in this sub-milestone. Detailed commands and logs are in `MILESTONE_19_2_A.md` and `milestone19.2-a-artifacts/`.

## M19.2-A.1 BIOS loader capacity and regression recovery (2026-12-01)

M19.2-A.1 replaces the working-tree fixed 9 × 128-sector BIOS image load (589,824-byte payload at `0x10000`, ending at the conventional-memory boundary) with a fixed 16 KiB stage 2 and validated `VYB1` version 2 metadata. Its 48-byte header carries both flat payload size and total linked memory footprint through `__kernel_end`; stage 2 E820-checks payload plus BSS, the EDD-bounded `0x10000–0x1fdff` bounce area and the bootstrap stack before reading. It checks the declared raw image extent and payload checksum, then copies only the stated payload bytes to `0x100000`. The kernel stack moved to 32 MiB with PMM reservation; linker assertions remain an independent kernel/BSS collision guard. README and `docs/boot/BIOS_LOADER_LAYOUT.md` describe the actual path.

Verified loader payload capacity is 16 MiB: a deterministic 16 MiB test image reached the kernel shell; malformed version, invalid destination, truncated disk and stack-overlapping linked-footprint tests were rejected. Additionally, the actual 595,232-byte M18 diagnostic kernel exceeded the former 589,824-byte limit by 5,408 bytes and booted through BIOS to the durable-commit probe before abrupt QEMU termination. This establishes a real kernel payload above the old limit. The actual current normal flat image is 588,432 bytes and its linked footprint including BSS is 878,460 bytes. Additive checksums detect accidental corruption only; they are not signatures. E820 range-union fragmentation is conservatively rejected.

Fresh regression evidence: BIOS/UEFI 1/2/4-vCPU boot and AP acknowledgement passed 12/12 under KVM and TCG; M12–M16 passed 16/16 using new private media and a fresh disposable SATA sentinel; M19.1 kernel-worker matrix passed 12/12 TCG plus 12/12 KVM; M17/M18 host VDFS tests passed 19/19 and checker 6/6; M19 CPU-local, queue, MADT, RSDP and trampoline host regressions passed 18/18; G3.1 display/IRQ smoke passed 4/4 after extending the test's per-command wait to 45 seconds; and fresh BIOS abrupt commit→UEFI journal replay passed on a separate disposable 64 MiB disk. The M18 probe was exactly 35 bytes with SHA-256 `945711e58dd0bf922e2072ccef7715f11d2b7b90ef86515512d2605f9bb5eeee`. The M12–M16 SATA sentinel remained unchanged at SHA-256 `e4a086fd9edf1890b075a67fa583b1c5f029fa6366e311529392acaafa91f748`.

Final machine results: **126 test cases PASS, 0 unresolved FAIL, 0 SKIP** (58 host assertions + 68 QEMU cases; build results are reported separately). Resolved exploratory failures are explicitly recorded in `milestone19.2-a1-artifacts/results.json`: initial UEFI media used an undersized FAT32 layout; one M12–M16 run had a prompt-count shortfall resolved by isolated rerun; one TCG worker test timed out while a duplicate TCG job was active and passed on serialized isolated reruns; and the initial G3.1 smoke wait was too short for TCG help output. Each affected test was rerun; initial outcomes remain documented. Historical repository-wide formatting errors were not rerun or reformatted. Exact commands/logs and machine evidence are in `MILESTONE_19_2_A1.md` and `milestone19.2-a1-artifacts/`.

M19.2-A.1 does not provide cryptographic boot authentication, arbitrary BIOS compatibility, or userspace SMP. It demonstrates a bounded raw BIOS loading contract on tested QEMU firmware, not power-loss or real hardware qualification.

## UEFI allocation portability follow-up (2026-12-01)

The VMware-reported `EFI_NOT_FOUND` was caused by a firmware-specific exact physical-page request in the UEFI loader: `AllocatePages(AllocateAddress=2, EfiLoaderData=2, 6 pages, 0x1000)`, which demanded `[0x1000,0x7000)`. The loader also relied on fixed low-memory addresses for the trampoline, optional page table, BootInfo and E820 array, plus a fixed 32 MiB stack. QEMU 11.1.3/OVMF's captured map marked `[0,0x87000)` Conventional, but this is not evidence of VMware's map. No VMware `GetMemoryMap` capture was available, so the specific VMware descriptor at `0x1000` remains unknown.

UEFI bootstrap allocations now use checked `AllocateMaxAddress` below 1 GiB and above 2 MiB, and BootInfo carries the selected stack bounds. The kernel verifies and reserves that stack; LoaderData (type 2) descriptors remain reserved in the E820 handoff so PMM cannot reclaim live page tables, trampoline, stack or handoff buffers. Kernel ELF segments retain exact linked-address allocation with expanded overflow/bounds checks. ExitBootServices now retries with fresh map keys, re-translates the map for each attempt, and does not call other Boot Services between the final map/key and each exit call. The diagnostic map, allocation ranges, and EBS attempt count are written to COM1.

Current verification: QEMU BIOS/UEFI 1/2/4-vCPU boot matrix on KVM/TCG passed 12/12; UEFI build and kernel build passed; allocation, identity-map bounds and LoaderData ownership host tests passed 4/4. The M12–M16 16-case SATA/QMP regression attempt passed 14 cases; two cases failed only the script's contiguous prompt-marker assertion because serial output interleaved the prompt marker. All command markers and the other subsystem assertions passed in those two logs, and all 16 SATA sentinel hashes matched. VMware Workstation 26H1 remains unverified (SKIP); do not say the VMware-specific failure is confirmed fixed until the documented reproduction boots and supplies the actual VMware descriptor map. See `docs/boot/UEFI_LOADER_LAYOUT.md`, `MILESTONE_19_2_A1.md`, and `milestone19.2-a1-artifacts/uefi-loader-fix/`.

## Graphics G0.2 update (2026-12-02)

G0.2 consolidates runtime xHCI ownership in VDBA: the legacy xHCI inspector is passive, VDBA scans the controller-reported port range with checked BAR bounds, and shell diagnostics expose keyboard/controller state without resetting a live controller. QEMU 11.1.3 enumerated its USB HID keyboard on BIOS and UEFI; no USB-exclusive key-injection path or physical HP/VMware hardware was verified. GOP console uses a bounded fallible 4 MiB RAM shadow when available, dirty-region presentation and batched text output; it retains direct-render fallback and existing PCD/PWT framebuffer attributes. No WC/PAT/MTRR changes were made. A fixed-capacity scrollback ring supports PgUp/PgDn/End while new output preserves the viewed history position. `kbdstat`, read-only `usb scan`, `gfxinfo`, `gfxbench`, and `dmesg` are available.

Verification: BIOS/UEFI QEMU smoke passed 12/12 across TCG and KVM, including 1/2/4 vCPU, xHCI enumeration, no-xHCI fallback, shell commands and screenshots. Focused host tests passed 39/39 (scrollback 3, renderer 7, ANSI 4, VDFS 19, checker 6). The M12–M16 16-configuration run had 15 initial passes; UEFI max-CPU mode hit a strict serial-marker count failure caused by interleaved concurrent test output, while both test tasks exited zero and the concurrent CPU/TLS lifecycle marker appeared. An isolated rerun passed all checks. The initial failure and rerun are both retained in `graphics-g0.2-artifacts/m16-regression/`. The disposable SATA sentinel hash remained unchanged. Framebuffer benchmark samples and variability are recorded in `graphics-g0.2-artifacts/benchmarks.json`; they are virtualized guest timing, not physical performance claims. G0.2 does not establish USB-only input, physical keyboard/mouse operation, VMware behavior, hotplug/reset recovery, or hardware write-combining. See `GRAPHICS_G0_2.md` and `graphics-g0.2-artifacts/`.

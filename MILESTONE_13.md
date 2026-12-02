# Milestone 13: userspace memory isolation

Date: 2026-10-08. Scope: current working tree, single BSP, four-level x86_64 paging. AGENTS.md, the complete audit, M12 report and M12 results were read before changes. No physical disks, flash, destructive cleanup or untrusted external executables were used. The audit's original snapshot and M12 artifacts remain historical evidence.

## Outcome

All ten bounded QEMU configurations passed the M12 regression and focused M13 checks. BIOS/UEFI, no SATA/SATA, default/max CPU and repeated SATA boots reach an interactive shell. Both original embedded programs exit successfully after isolation tests. Every boot recovers from 13 deliberate child faults. Root PID 1 and idle TID 2 survive; timer ticks continue. Shell commands `help`, `echo isolated`, `sysinfo` and `ps` work after those faults. Writable test-disk hashes remain unchanged.

This establishes the tested ownership/copy boundary, not a general secure-userspace claim. Remaining risks are listed below.

## Architecture and invariants

| Region | Policy |
| --- | --- |
| `0x0000008000000000..0x0000010000000000` (end exclusive) | Dedicated lower-canonical PML4 slot 1; private user tables and frames |
| User ELF text at `0x0000008000400000` | Static ET_EXEC; executable segments validated; no W+X |
| brk at user base + `0x20000000`; mmap at base + `0x100000000` | Owned anonymous pages only |
| User stack below `0x000000ffffff0000` | 64 KiB, writable and NX |
| Kernel identity/direct mappings, MMIO and other roots | Borrowed supervisor mappings; never owned, modified or freed by a user address space |

`kernel/src/vcl/memory/address_space.rs:75` creates a private PML4, rejects occupied kernel slot 1 and clears USER on borrowed roots. `kernel/src/paging.rs:265` reserves that slot against kernel mapper use. Explicit records identify private tables and exact VA/frame/protection ownership. Walkers (`address_space.rs:116`, `:197`) check parent permissions, ownership and huge-page bits before interpreting an entry as a table pointer. User allocation cannot accept an arbitrary caller-supplied physical frame.

Ranges use checked arithmetic and the dedicated canonical region (`address_space.rs:42`). Page protections support NONE, READ, READ|WRITE and READ|EXEC; write/execute without read and W+X are rejected. PROT_NONE retains an owned frame with PRESENT clear. Each process is bounded to 256 user pages, 513 private table frames and 32 VMA records.

## Changes

- `kernel/src/vcl/memory/mod.rs`: constructors and every actual copy validate current-process ownership, PRESENT/USER and effective write permission for every touched page. Copy preflights the entire buffer, then uses supervisor physical aliases while holding the IRQ-masking process lock. Mapping changes use the same lock on the BSP, preventing mapping TOCTOU during copies. Bad pointers return EFAULT. Typed copies require an unsafe `UserValue` contract: valid bit patterns, initialized bytes, no padding. Known ABI structures have size assertions.
- `address_space.rs:375`, `:429`, `:441`: anonymous mmap, munmap and mprotect preflight entire operations, track VMA splits and reject supervisor/foreign/huge mappings. Active leaf changes invalidate TLB entries before frame release. Empty PT/PD/PDPT tables are unlinked, CR3 is reloaded before table release, and ownership records are removed. Inactive roots flush on activation with PCID disabled. Drop (`:473`) refuses active-root destruction and frees only recorded owned resources.
- `kernel/src/vcl/syscall.rs`: unsupported mapping flags/file/shared/huge requests fail; no fabricated success without an address space. mmap requires private anonymous mapping, fd -1, offset 0. getcwd releases the process lock before calling copy helpers; output buffers and ignored copy errors are corrected. FS/GS setter addresses are bounded before WRMSR.
- `kernel/src/vcl/memory/protection.rs`: require NX and four-level paging, enable CR0.WP, disable PCID, conditionally enable SMEP/SMAP using CPUID. Kernel copies do not access user virtual addresses and need no STAC window. Exception/IRQ entry clears AC before Rust; exception entry also clears DF.
- `kernel/src/vdba/interrupts/idt.rs`: synchronous CPL3 faults log identity/vector/error/address and use M12's safe child exit/reaper. Kernel faults and machine/double faults remain fatal.
- `kernel/src/vcl/loader/elf.rs` and `memory/stack.rs`: use owned allocation; checked segment arithmetic and entry validation. Reject dynamic/interpreted ELF, overlaps, unsupported regions and W+X. Both original userland linkers move to the dedicated region with large code model; compact static ELF output preserves the BIOS loader budget.
- `kernel/src/vcl/memory/tests.rs` and `userland/isolation_test/`: controlled child fixtures exercise ownership/copy/memory syscalls and faults. Root never executes a userspace integration fixture inside PID 1. M12 disk diagnostics remain opt-in only.

The ABI is intentionally narrower than Linux: low-address ELF, ET_DYN/interpreters, shared/file/huge mmap and replacement of existing MAP_FIXED pages are unsupported. Unmapped munmap is rejected. Existing embedded programs were rebuilt for the new address region.

## Verification evidence

`milestone13-artifacts/results.json` contains ten configurations, with every recorded acceptance boolean true: `bios`, `bios-sata`, `uefi`, `uefi-sata`, `bios-sata-reboot`, `uefi-sata-reboot`, `bios-max`, `uefi-max`, `bios-sata-max`, `uefi-sata-max`. `security-results.json` additionally records fault sequences, disk hashes, hardware registers and the ten named isolation checks per configuration. Serial/state files and PNG captures are named after each configuration.

| Requested isolated test | Result and evidence |
| --- | --- |
| Kernel address passed to copy | EFAULT; current owned-page checks and Ring 3 syscall fixture |
| Unmapped/noncanonical pointers | EFAULT, including noncanonical FS/GS request |
| Cross-page invalid buffer | Rejected across 2 MiB PT boundary; write preflight leaves valid first page unchanged |
| Read-only pages | Output rejected; PROT_NONE rejects access; restored RW succeeds |
| Kernel mmap/mprotect/munmap | EFAULT; no borrowed-table changes |
| Huge-page handling | Synthetic PML4/1 GiB/2 MiB entries rejected before pointer following; MAP_HUGETLB rejected |
| Cross-process isolation | Same VA in independent address spaces has different frames and contents; freeing one preserves the other |
| Allocation/teardown | 16 repeated independent-space cycles restore PMM baseline; final unmap also restores baseline before process exit |
| User faults/recovery | Three rounds of four faults plus NX fetch; each child retired/reaped, root/idle and PMM baseline checked |
| Valid userland/shell | Trusted C fixture passes 23 checks; original hello/scheduler children exit 0; four shell commands work |

Expected actual exception error sequence on every boot: `[5,4,7,0]` repeated three times, then `21`. Vectors are `[14,14,14,13]` repeated three times, then `14`: supervisor read, unmapped read, RX write, noncanonical access, and NX instruction fetch respectively. The NX fault is a present-page protection fault, not merely an unmapped fetch. Assertions inspect actual child exit status and frame counts, rather than relying solely on printed PASS markers.

QMP samples verify CR0.WP, PCID disabled and feature-dependent SMEP/SMAP. Default CPU CR4 is `0x620`; max CPU CR4 is `0x300620`. Separate GDB samples after shell entry show `[current TID,current PID,idle TID,switches,ticks]`:

- Default: `[1,1,2,46,4643]` to `[1,1,2,46,6960]`.
- Max: `[1,1,2,48,4856]` to `[1,1,2,48,7068]`.

The shell has no runnable competitor after tests, so the switch count is stable in these late samples; M12 worker assertions exercise actual timer preemption and sleeper wakeup earlier. CPU state remains in the root shell with interrupts enabled. BIOS and UEFI/max/SATA screenshots were visually inspected and show command output, PID 1 running and the prompt.

The disposable 64 MiB disk contains deterministic nonzero data throughout. Its complete SHA-256 remains `e4a086fd9edf1890b075a67fa583b1c5f029fa6366e311529392acaafa91f748` after writable SATA boots and repeated boots. This proves raw test-data preservation, not formatted-filesystem crash consistency.

Builds were incremental: ownership, user copies, focused tests, hardware hardening and empty-table reclamation. An initial wire-layout assertion failed (VclStat was incorrectly assumed 96 bytes); inspection corrected it to 88 before successful verification. Final kernel build evidence is `build-reclaim.log`; UEFI/driver build evidence is `build-final.log`; final ISO evidence is `build-iso-final.log`. Final flat kernel size is 580304 bytes versus the enforced 589824-byte BIOS budget. Affected-file rustfmt and whitespace checks pass. No exhaustive whole-repository lint/test suite exists.

## Reproduction

Run from repository root with nightly Rust/rust-src, GCC/binutils, NASM, QEMU, OVMF, Python 3, GDB, xorriso, dosfstools and mtools installed. The harness uses `/usr/share/edk2/x64/OVMF.4m.fd`. Test scripts create disposable file-backed media only; BIOS boot media use a snapshot while SATA media remain writable for hash verification.

```sh
make all uefi drivers
bash milestone13-artifacts/build-iso.sh
python3 milestone13-artifacts/verify.py
python3 milestone13-artifacts/inspect-live.py
python3 milestone13-artifacts/inspect-live.py max
```

The matrix waits at most 30 seconds for a prompt, uses bounded monitor operations, sends shell input and captures serial/register/PIC/display state before shutdown. GDB subprocesses are bounded. Reproduction overwrites milestone-local disposable media and captures, not physical media or historical M12 artifacts. `verify.py` returns nonzero if an acceptance boolean fails. Screenshots are captured as PPM; included PNGs are converted copies.

## Remaining risks and next milestone

No acceptance check failed in the tested matrix. Real hardware, SMP, long-duration stress, exhaustive OOM injection and broad hostile-binary campaigns remain unverified. These results do not prove every syscall or kernel unsafe path secure.

- No SMP remote TLB shootdown or multi-CPU page pinning; process-lock copy reasoning is BSP-only. LA57 is unsupported and PCID disabled.
- Extended FPU/SIMD state and per-thread FS/GS state are not fully switched. Address validation prevents noncanonical WRMSR faults but does not provide TLS isolation.
- Global allocator alignment above 16 bytes remains an audit issue. Kernel direct-map memory remains supervisor RWX; trusted kernel bugs can still bypass ownership.
- Blocking/long syscalls can cause denial of service; fork/clone/wait/futex and other compatibility paths remain incomplete. Memory quotas help but exhaustive allocation-failure tests are absent; a failed partial table construction may retain bounded owned empty tables until address-space Drop.
- Broader UEFI executable, filesystem and driver input/locking risks remain. Only the static userspace loader path was narrowed and hardened here. Kernel/NMI/machine/double faults are not recoverable through child containment.
- New `UserValue` implementations require review of initialization and padding. General untrusted application execution is not endorsed.

Recommended next milestone: extended CPU/TLS isolation, allocator alignment, bounded syscall execution and allocation-failure injection, followed by focused executable/filesystem input validation. Preserve the existing boot/fault/disk matrix as the regression gate.

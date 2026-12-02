# VeyOS Milestone M19.2-A.1 — BIOS Loader Capacity and Regression Recovery

**Status: PASS for the scoped BIOS capacity and regression-recovery milestone.** The BIOS loader now has a versioned, size-aware stage-2 contract. A 16 MiB padded image was loaded, checksum-verified and executed through shell startup; a separate 595,232-byte M18 diagnostic kernel also exceeded the former limit and booted in BIOS. BIOS/UEFI 1/2/4-vCPU checks passed under KVM and TCG; M12–M16 passed 16/16; M19.1 kernel-worker tests passed 24/24; and a fresh BIOS abrupt-stop/UEFI replay passed on a disposable SATA image.

## Root cause

At the start of this milestone the working-tree BIOS stage 1 read exactly 9 × 128 sectors, or 589,824 bytes, to physical `0x10000`. That ended at `0xA0000`, the conventional-memory/VGA/ROM boundary. The current flat kernel was 588,432 bytes, leaving 1,392 bytes. The limit came from a fixed multi-call read in stage 1, the image being a raw boot sector followed immediately by the kernel, and the low-memory destination—not merely a build assertion. A naïve larger read would overwrite firmware-reserved low memory. Separately, the kernel's fixed 5 MiB bootstrap stack would overlap a sufficiently large kernel image.

The UEFI path did not use that BIOS raw-image layout; it loads the ELF through the UEFI file protocol. It remains separate.

## Implemented changes

- Stage 1 remains exactly one signed 512-byte sector. It validates INT 13h Extensions and loads a fixed 32-sector/16 KiB stage 2 at `0x8000`.
- Added version 2 of the `VYB1` metadata header in the stage-2 slot. It includes exact payload bytes, LBA, sector count, fixed load/entry addresses, payload capacity, linked memory footprint through `__kernel_end` (including BSS), additive payload checksum and header checksum. The host packager validates the same contract and refuses over-capacity input rather than truncating it.
- Stage 2 captures a bounded E820 map, validates the A20 probe locations before writing/restoring them, enables and verifies A20, checks EDD disk extent, then validates the complete payload+BSS footprint, bounce range and stack range against E820 with checked bounds. It fails closed with a BIOS/debugcon diagnostic on invalid metadata, missing disk extent, read errors, checksum mismatch or unsafe memory.
- Kernel reads use a `0x10000–0x1fdff` bounce range and at most 127 sectors per EDD request, avoiding the 64 KiB transfer-boundary problem. Stage 2 copies each chunk in protected mode and returns through a 16-bit protected-mode descriptor before invoking BIOS services again.
- The final kernel payload is loaded at `0x100000`. The stack moves to `0x02000000`; the PMM reserves its 64 KiB range. The linker now places BSS after image sections and asserts the linked kernel/BSS end stays below the stack and 1 GiB identity-map ceiling.
- UEFI loader source retains its ELF loading, GOP, memory-map and AP startup behavior; its stack placement was already adjusted as part of the M19.2-A working-tree changes and was rebuilt here.
- Added a reproducible private-media builder, loader contract host tests, size-boundary QEMU test, malformed-image rejection test, and Make targets.

## Size evidence

| Case | Payload bytes | Result |
|---|---:|---|
| Actual flat kernel | 588,432 | PASS, loader verification and shell prompt |
| Actual M18 diagnostic kernel | 595,232 | PASS, 5,408 bytes beyond old limit; BIOS crash marker then UEFI replay |
| Just below prior limit | 589,823 | PASS |
| Just above prior limit | 589,825 | PASS |
| Deterministic padded test | 2,097,152 | PASS |
| Deterministic padded test | 4,194,304 | PASS |
| Declared new maximum | 16,777,216 | PASS |
| Over new maximum | 16,777,217 | PASS rejection by packager |

For successful padded cases, the current executable kernel is the leading payload and deterministic bytes extend the load/checksum span. The 16 MiB result verifies loader capacity and a real handoff to the existing kernel; it does not claim that the kernel's code and BSS themselves are 16 MiB. Near-limit boot took 13.246 seconds under TCG in the recorded test environment.

Four QEMU negative cases passed: truncated declared disk extent, malformed metadata version, a self-consistent but disallowed destination/entrypoint, and a self-consistent BSS footprint crossing the reserved bootstrap stack. Stage 2 emitted the expected diagnostics and did not reach the shell.

## Memory and compatibility

For the current kernel the flat payload is 588,432 bytes and linked footprint is 878,460 bytes (`__kernel_end = 0x1d677c`). The BIOS header is version 2 / 48 bytes. The validated map is in `milestone19.2-a1-artifacts/memory-map.json`; the handoff layout and boundaries are in `docs/boot/BIOS_LOADER_LAYOUT.md`. The disk payload is capped at 16 MiB; the separately declared payload+BSS footprint must be covered by a single usable E820 entry and cannot overlap reserved E820 regions, the 32 MiB stack reservation or the bootstrap identity-map ceiling. Fragmented maps are rejected conservatively. Low boot-stage placement is fixed by BIOS conventions; the PMM reserves the first 2 MiB, including early page tables and the later AP trampoline.

The boot payload checksum is an additive integrity check, not cryptographic authentication. The disk format is a custom fixed-LBA raw image, not a filesystem. This work does not provide secure boot or signature verification.

UEFI continues using `BOOTX64.EFI`, `kernel.elf`, OVMF and a FAT ESP. UEFI boot was observed at 1, 2 and 4 vCPUs on both KVM and `tcg,thread=multi`; AP startup acknowledgements appeared for each AP. This is separate from the BIOS raw loader capacity contract.

## Verification results

- BIOS stage 1 size: 512 bytes; stage 2 slot: 16,384 bytes.
- BIOS contract host tests: 15/15 PASS, including metadata footprint/payload bounds.
- M17/M18 shared VDFS fault-injection/journal host tests: 19/19 PASS; read-only checker tests: 6/6 PASS.
- M19 host regressions rerun: CPU-local 6/6, run queue 3/3, MADT 4/4, RSDP 3/3, trampoline layout 2/2 PASS.
- M12–M16 historical 16-configuration matrix: 16/16 PASS using the new BIOS image, new UEFI ISO and a newly created disposable sentinel disk; all per-case regression booleans were true and the sentinel SHA-256 remained `e4a086fd9edf1890b075a67fa583b1c5f029fa6366e311529392acaafa91f748`.
- BIOS/UEFI boot/AP-start matrix: 12/12 PASS across KVM and TCG, each firmware at 1/2/4 vCPUs; logs verify the expected number of AP startup acknowledgements.
- M19.1 extended scheduler matrix: TCG 12/12 and KVM 12/12 PASS, including kernel-worker `smptest`, forced-off mode, GPU-present, SATA sentinel and QMP reset cases. The first TCG BIOS+GPU attempt timed out while a stale duplicate TCG job was active; two serialized isolated reruns passed and the initial outcome is retained under `smp-tcg/`.
- Aggregate final evidence: **126 PASS, 0 unresolved FAIL, 0 SKIP** (58 host assertions and 68 QEMU cases); builds are counted separately in `results.json`. Resolved exploratory attempts are listed there rather than hidden. The M16 `uefi-sata-max` case had one prompt-count shortfall on its first run despite all commands and functional assertions appearing; an isolated repeat passed every assertion.
- M18 abrupt-stop commit/replay: PASS on a newly created 64 MiB disposable SATA image using KVM; BIOS QEMU was SIGKILLed after durable commit and before home metadata writes, UEFI replay completed, and the host checker reported clean VDFS v2. The exact 35-byte probe SHA-256 was `945711e58dd0bf922e2072ccef7715f11d2b7b90ef86515512d2605f9bb5eeee`; current evidence is `m18-crash/abrupt-replay-m19a1-20261201-082148.json`.
- G3.1 GPU interrupt smoke: BIOS/UEFI fallback and VirtIO-GPU 2D paths passed 4/4 after using a 45-second per-command timeout (the initial 12-second TCG smoke attempt timed out on `help`; that attempt remains recorded as a resolved harness timeout). MSI-X vector `0x41`, IRQ completions, used-ring advancement, scheduler wakeups, polling fallback and QMP reset recovery were observed. QMP PPM screenshots are in `milestone19.2-a1-artifacts/g31/screenshots/`.

Exact logs and JSON are under `milestone19.2-a1-artifacts/`. The old working-tree `cargo fmt --check` failure was not rerun or fixed through unrelated formatting.

## Reproduction

```sh
# Build current kernel and UEFI loader into the repository/private targets.
make m19.2-a1-build

# Loader contract and parser cases.
make m19.2-a1-host-tests
make m19.2-a1-full-host-tests

# Actual QEMU size cases, including 16 MiB and malformed/truncated rejection.
python3 milestone19.2-a1-artifacts/size_matrix.py
python3 milestone19.2-a1-artifacts/loader_rejection_tests.py

# BIOS/UEFI x 1/2/4 vCPU with both accelerators.
python3 milestone19.2-a1-artifacts/boot_matrix.py

# Restored M12–M16 full 16-case regression (bounded by 900 s).
timeout 900 python3 milestone19.2-a1-artifacts/m16-regression/verify-regression.py

# M19.1 worker scheduler regression (each bounded by 900 s).
timeout 900 python3 milestone19.2-a1-artifacts/run_smp_tcg_matrix.py
timeout 900 python3 milestone19.2-a1-artifacts/run_smp_kvm_matrix.py
```

M18 replay and graphics IRQ regressions use these additional targets/scripts:

```sh
make m19.2-a1-m18-replay
timeout 300 python3 milestone19.2-a1-artifacts/g31/smoke-bounded-extended.py
```

The M18 target builds the journal diagnostic kernel into `/tmp/veyos-m19.2-a1-m18-target`, creates a new image under `milestone19.2-a1-artifacts/m18-crash/`, uses KVM, abruptly stops BIOS QEMU after the commit marker, then boots UEFI to replay. None of these commands accesses a physical disk or runs `make flash`.

## Remaining risks and M19.2-B readiness

- Only additive checksums protect raw BIOS payload metadata/data; authenticated boot is absent.
- The E820 policy rejects some valid fragmented maps rather than attempting complex range-union validation.
- The loader's fixed stage-2 and low-memory conventions still require legacy BIOS EDD support.
- The 16 MiB test proves the loader can move that payload and execute the current kernel prefix, not that a production kernel of that size has complete section/memory ownership validation.
- M19.2-B can proceed with bounded E820 range-union support, additional malformed-image fuzz cases and alternate BIOS firmware coverage. Userspace SMP and TLB shootdown remain a separate gate.

## UEFI firmware allocation follow-up (2026-12-01)

The reported VMware Workstation 26H1 failure is in the UEFI path, separate from the BIOS raw-image capacity work above. The failing source request was `AllocatePages(AllocateAddress=2, EfiLoaderData=2, pages=6, address=0x1000)`, requiring `[0x1000,0x7000)`. The firmware returned `EFI_NOT_FOUND`; this is a failed exact-address allocation, not evidence of insufficient VM RAM. The old path also hardcoded a trampoline at `0x7000`, an optional PD at `0x8000`, BootInfo at `0x7e00`, E820 storage at `0x9000`, and the UEFI bootstrap stack at 32 MiB.

UEFI now uses checked `AllocateMaxAddress` allocations for page tables, the 64 KiB bootstrap stack, trampoline, BootInfo/map pages, optional framebuffer PD and optional boot-driver module. These allocations are constrained to aligned physical ranges `[2 MiB, 1 GiB)`, which are reachable in the initial identity map and representable by the current PMM. The kernel's linked ELF span remains an exact `AllocateAddress` request because current VeyOS ELF segments are not relocatable; segment file/memory bounds, page arithmetic, entry point and the 4 GiB identity-map coverage are checked before that request. BootInfo is 88 bytes and carries the dynamic stack bounds; BIOS continues to provide its established 64 KiB stack. UEFI EfiLoaderData descriptors translate to reserved E820 entries, preventing PMM reuse of live bootstrap/handoff pages.

`ExitBootServices` now uses a bounded four-attempt fresh-key loop. The loader rebuilds the translated map for each key and makes no other Boot Service call between that successful `GetMemoryMap` and `ExitBootServices`; buffer growth restarts from a fresh map. UEFI logs the descriptor map over COM1, exact allocation parameters/results, and the number of successful EBS attempts. A 512-descriptor limit is explicitly checked rather than truncated.

Verification on the final implementation: UEFI loader and kernel builds pass; checked allocation/overflow/mapping/ownership host tests pass 4/4. QEMU 11.1.3 BIOS/UEFI at 1/2/4 vCPUs on KVM and TCG passed 12/12. The final UEFI KVM smoke reached `_start` and the shell; OVMF reported 112 descriptors with 48-byte descriptor records, and EBS succeeded on attempt 1. The log recorded BootInfo/map at `0x06080000` (4 pages), page tables at `0x05fcb000` (6 pages), stack `[0x05fbb000,0x05fcb000)` (16 pages), and trampoline at `0x0616b000` (1 page). All are below 1 GiB and above the 2 MiB low-memory exclusion. The tested QEMU map's first conventional descriptor covers `[0,0x87000)`; this is QEMU evidence and does not identify VMware's descriptor at `0x1000`.

The M12–M16 16-case KVM regression was also attempted with a fresh private SATA sentinel: 14 cases passed, and 2 (`uefi-max`, `bios-sata-max`) failed only the harness's contiguous `[SHELL] prompt ready` marker check. All expected command markers were present in both logs, and the missing prompt marker was split by concurrent serial output (`[SHELL] prompt re...ady`); all other process, fault, allocator and VDFS checks passed, and all 16 cases reported an unchanged SATA sentinel SHA-256 of `e4a086fd9edf1890b075a67fa583b1c5f029fa6366e311529392acaafa91f748`. These two cases remain recorded as FAIL for that exact log assertion, not silently waived. The exact per-case output is in `milestone19.2-a1-artifacts/uefi-loader-fix/m16-regression/results.json`.

VMware itself remains **SKIP / unverified**: this workspace has QEMU 11.1.3 and OVMF, but no VMware Workstation 26H1 runtime and no original VMware memory-map capture. `docs/boot/UEFI_LOADER_LAYOUT.md` contains the old allocation details, current ownership protocol, QEMU descriptor evidence and a reproduction procedure that keeps VM RAM unchanged and captures the new COM1 map on the affected VMware VM. Do not claim VMware 26H1 is fixed until that procedure boots successfully and the VMware-specific log is retained.

# VeyOS Milestone M19.0 — x86_64 SMP Bootstrap

**Result: PASS for ACPI/xAPIC AP bootstrap and parked CPUs in QEMU BIOS and UEFI; no SMP scheduling is enabled.** This is bootstrap evidence, not proof that the kernel's general services are SMP-safe.

## Architecture and changes

- BIOS obtains the RSDP through the existing low-memory scan. UEFI now passes the ACPI 2.0/1.0 configuration-table RSDP in `BootInfo`; ACPI validates the RSDP and SDT checksums and parses MADT entries. MADT Type 0 and Type 9 processors are bounded, enabled-state aware, and duplicate enabled APIC IDs are rejected. Parsing has a fixed 32-processor table limit.
- The BSP assigns logical slots independently of APIC IDs, checks xAPIC support, then starts APs serially with bounded INIT/deassert/two-SIPI delivery checks. x2APIC mode and APIC IDs above 255 are deliberately unsupported and remain disabled. No AP startup IPI is sent when discovery or capability validation fails.
- The position-independent-in-practice real-mode image is assembled by `kernel/build.rs`, copied to physical `0x8000` (SIPI vector 8), and uses a configuration block at `0x9000`. It loads the current PML4, enables PAE and the existing NX policy, switches to long mode and jumps to a dedicated Rust AP entry. The low-memory trampoline/config range is checked for alignment, overlap and size. Current VMM identity mappings cover these low addresses and the AP stack/descriptor mappings.
- The BSP allocates a separate three-page stack and GDT/TSS for each AP. Each AP validates logical/APIC identity, loads its own GDT/TSS, the shared IDT, enables its local xAPIC and applies the kernel's baseline FPU/SSE policy. It publishes ONLINE/PARKED using release/acquire atomics and enters `cli; hlt`. Timed-out stacks are retained because a late AP may still be using them.
- `cpuinfo` reports actual discovered slots and states. Scheduler CPU count remains one. APs do not touch the heap, filesystem, graphics, shared scheduler, or normal device services after bootstrap.

## Verification

| Check | Result | Evidence |
|---|---:|---|
| BIOS 1/2/4 vCPU boot and shell | PASS | `milestone19.0-artifacts/regression-matrix.json`, `serial/bios-*.log` |
| UEFI 1/2/4 vCPU boot and shell | PASS | same matrix, `serial/uefi-*.log` |
| BIOS and UEFI 2-vCPU QMP reset/rebootstrap | PASS | same matrix and `*-2-reset.log` |
| AP long-mode entry, per-CPU descriptor/LAPIC setup, parked acknowledgement | PASS | `[SMP:AP]` and `[SMP] CPU…parked and acknowledged` in serial logs |
| MADT, RSDP and trampoline-layout host tests | PASS, 9 tests | `make m19-host-tests` output summarized in `results.json` |
| VDFS checker regression | PASS, 6 tests | `milestone19.0-artifacts/m18-checker-tests.log` |
| M18 VDFS/journal host regression | PASS, 19 tests | `milestone19.0-artifacts/m18-host-tests.log` |
| Established M12–M16 regression matrix | PASS, 16/16 | `regression-matrix.json:m12_m16_regression`, per-case state/logs and SATA sentinel hashes under `m12-m16-regression/` |
| `cargo fmt --check` | FAIL (pre-existing/unrelated formatting debt) | per-crate logs in artifact directory; no mass-formatting applied |
| AP startup fault injection / SMP service stress | SKIP | no deterministic hardware startup mock or multicore service-safety harness exists; details below |

The BIOS image is a private 1.44 MiB image built under `milestone19.0-artifacts/`; BIOS QEMU uses snapshot mode. UEFI boots a private ISO. No host disk was attached or changed. The QMP reset test verifies the shell and AP startup a second time. QEMU runs are bounded by the runner's startup/command deadlines and outer Make timeout.

The dedicated 16-configuration M12–M16 regression matrix also passed on the M19 build. It covers BIOS/UEFI, SATA/no-SATA, default/max CPU profiles, fixture present/absent, shell/process/memory checks, and SATA sentinel hashes. All 16 state records passed; each SATA case reports `disk_unchanged=true`. Its private image and logs are under `milestone19.0-artifacts/m12-m16-regression/`. M17/M18-specific QEMU abrupt-stop replay was not rerun in this milestone because kernel changes are confined to boot/CPU state; M18 host journal/recovery and checker suites were rerun. The M18 test source and prior QEMU crash-replay evidence remain untouched and are not represented as new M19 QEMU executions.

## Fault coverage and limitations

Host tests reject malformed/truncated MADT records, duplicate enabled IDs, invalid RSDP length/checksum, and overlapping/unaligned trampoline/config regions. Actual QEMU covered missing APs only through 1-vCPU configurations; AP startup timeout, failed INIT/SIPI, malformed firmware tables, AP stack allocation failure, over-capacity topology, and publication races are not hardware-injected and are SKIP. No AP startup timeout mock is implemented yet.

M19.0 has no AP scheduler, GS-based CPU-local accessor, per-CPU interrupt stack separate from the allocated kernel-stack pages, TLB shootdown, allocator/PMM/VFS/VDFS/graphics/console SMP conversion, AP wake protocol, hotplug, x2APIC, or SMP lock stress. The single shared IDT is immutable after BSP setup. The AP startup path has a narrow local init sequence but broad kernel code remains BSP-only. The hardware validation covers QEMU TCG/OVMF and PC-compatible xAPIC only.

The workspace's repository-wide `cargo fmt --check` is not directly applicable at root (no root Cargo.toml); kernel and UEFI crate checks report formatting differences. Those were recorded rather than applying unrelated mass formatting.

## Reproduction

From repository root:

```sh
make m19-build
make m19-host-tests
python3 -m unittest tools/test_vdfs_check.py -v
python3 milestone19.0-artifacts/qemu_matrix.py
# Existing full 16-case M12-M16 suite, isolated to M19 artifacts and disposable disks:
timeout 600 python3 milestone19.0-artifacts/run-m12-m16-regression.py
# M18 actual-module journal/replay and checker suite (read-only source tests):
rustc --edition=2021 --test -C opt-level=2 tools/vdfs_host_tests.rs -o /tmp/veyos-m19-vdfs-host-tests
RUST_MIN_STACK=16777216 timeout 120 /tmp/veyos-m19-vdfs-host-tests --test-threads=1 --nocapture
python3 -m unittest tools/test_vdfs_check.py -v
# Combined bounded target (build + focused host tests + 7 BIOS/UEFI QEMU cases):
timeout 360 make m19-qemu-matrix
```

Requires NASM, Rust toolchain configured by the repo, QEMU (`qemu-system-x86_64`), OVMF at `/usr/share/edk2/x64/OVMF.4m.fd`, `mkfs.fat`, `mtools`, and `xorriso`. The QEMU runner records exact commands, QMP CPU state, serial output, and QEMU guest-error logs. It runs only private M19 images; do not substitute a physical disk.

## M19.1 recommendation

Add an AP wait/wakeup protocol and per-CPU GS state, then convert only the scheduler, interrupt routing, allocator/PMM and console primitives required for controlled cross-CPU work. Keep filesystem and graphics services pinned to BSP until lock ordering, IRQ safety, and DMA ownership are explicitly SMP-tested. Do not enable multicore scheduling before TLB shootdown and teardown ownership are designed.

# VeyOS Milestone 16: VDFS Reliability, Persistence & Blocking I/O

Date: 2026-10-25. Status: implemented targeted VDFS/storage/sync changes; verified clean-reboot persistence on a disposable QEMU image. This milestone does not establish power-loss consistency, production readiness, full POSIX behavior, or general OS security.

## Initial findings

Source inspection confirmed that VDFS v1 decoded raw metadata without validating all geometry and ownership relationships before use. Some device range arithmetic was unchecked; mount could mark a filesystem dirty before discovering corrupt metadata. VDFS unmount did not guarantee a storage flush, while `BlockDevice::flush` defaulted to success even for devices without flush support. AHCI did not implement ATA cache flush. Linux `fsync`/`fdatasync` were not dispatched. File growth could exhaust the fixed extent list despite adjacent free extents; sparse growth and truncate expansion did not consistently zero newly visible bytes. The existing VFS serialized storage access, and the M15 pipe tests already exercised scheduler-backed waits, wakeups, EOF and broken-pipe behavior.

The v1 layout is retained. Validation intentionally supports the current implementation's geometry: 4 KiB filesystem blocks, two bitmap blocks, 32 inode-table blocks / 512 inodes, and the current direct extent capacity. No on-disk format fields or version were changed.

## Changes

- Added checked superblock/device geometry validation and full mount-time metadata validation for bitmap counters, reserved bits, inode identity/checksum/type, extents, file sizes, directory records, root directory and allocated data ownership. Corrupt/unsupported layouts are rejected before dirtying or otherwise modifying the superblock.
- Hardened block range, bitmap arithmetic, extent map/release and unaligned on-disk structure access. Extent release validates the whole range before changing counters/bits.
- Fixed adjacent extent coalescing and allocation rollback on capacity failure. Sparse writes and truncate growth expose zeroes rather than stale disk contents. File and directory creation roll back owned allocations on construction failures where the operation can do so safely.
- Added VDFS `sync`/unmount flush ordering and propagation. Unsupported block-device flushes now return an error by default. AHCI issues ATA FLUSH CACHE EXT/CACHE when the IDENTIFY data says write cache is enabled and cache flush is supported; disabled cache needs no command. AHCI validates device ranges.
- Added Native syscall 46 and Linux x86_64 `fsync`/`fdatasync` numbers 74/75. They validate the descriptor, serialize with VFS file I/O and return the underlying flush result; both currently flush the whole filesystem/device. Unsupported descriptor types fail rather than report success.
- Added optional userspace persistence fixture and hardware persistence diagnostic. Destructive format/seed behavior is compiled only with `m16-vdfs-persistence-test` and additionally requires the exact QEMU fw_cfg opt-in token. It rejects nonblank media. Normal boot does not run the formatter.
- Added in-memory corruption, bounds, flush-failure, multi-block/random-offset, remount, disk-full rollback, sparse-zero and truncation-zero tests. The VDFS test runner is part of the existing boot self-test path.

Files implementing M16 include `kernel/src/block.rs`, `kernel/src/vdfs/{superblock.rs,bitmap.rs,object.rs,mod.rs,tests.rs}`, `kernel/src/drivers/ahci.rs`, `kernel/src/vfs/bootfs.rs`, `kernel/src/vfs/tests.rs`, `kernel/src/vcl/{abi.rs,dispatch.rs,syscall.rs,fs.rs,compat/linux.rs,compat/native.rs}`, `kernel/Cargo.toml`, `Makefile`, and `userland/compat_test/test.c`. Diagnostic scripts/evidence are in `milestone16-artifacts/`. The workspace contained pre-existing M12–M15 modifications; those were preserved.

## Verification

Every status below is based on an executed bounded command or is explicitly marked SKIP. Exact per-configuration output and machine state are retained under `milestone16-artifacts/`.

| Test | Status | Evidence |
|---|---|---|
| Final BIOS image build (`timeout 120 make`) | PASS | `final-build-bios.log`, exit 0 |
| Final UEFI and drivers build (`timeout 120 make uefi drivers`) | PASS | `final-build-uefi-drivers.log`, exit 0 |
| Final default BIOS/no-SATA smoke boot | PASS | `final-default-nosata-serial.log`; VDFS suite and shell prompt markers, no panic; QEMU stopped by 25-second bound |
| In-memory VDFS lifecycle, format/remount/read/delete, metadata corruption rejection, no-superblock-mutation on rejected mount, flush error propagation, 70,000-byte multi-block pattern/random patch/remount, disk-full rollback/free-space recovery, sparse and truncate zeroing | PASS | `[VDFS-TEST] complete` in boot serial logs; `bios-nosata-serial.log`; the same self-test runner is exercised in the 16-configuration matrix |
| VFS nested directory/file lifecycle and scheduler/pipe regressions | PASS | VFS boot self-test and M15 fixture assertions in each matrix log |
| M12–M15 regression matrix | PASS, 16/16 | `regression-matrix.json`, per-configuration serial/debug logs, QMP state and screenshots; all result booleans true |
| SATA data preservation on the non-formatting regression matrix | PASS | Full SHA-256 unchanged on the disposable sentinel image for every SATA boot/reboot case |
| VDFS storage persistence across BIOS seed → UEFI reboot/remount/read | PASS | `persistence-e2e.json`, `persist-e2e-bios-seed-serial.log`, `persist-e2e-uefi-reboot-serial.log`; exact 3-file/78,210-byte deterministic payload verification |
| Userspace Linux `fsync` and VDFS flush | PASS | `[TEST:M16] userspace fsync PASS` in BIOS and UEFI serial logs; AHCI logs report write cache enabled and `ATA FLUSH CACHE EXT command issued` |
| Forced device read/write errors and partial hardware writes | SKIP | No block I/O fault-injection facility exists in this driver/test setup; in-memory flush failure injection is covered |
| Sudden power loss / crash recovery | SKIP | Out of scope; no journal or transactional on-disk update protocol |
| Concurrent VDFS mutating operations / SMP storage stress | SKIP | Current exercised architecture is BSP-oriented and VFS serializes operations; no concurrency/failure injection harness was added |
| Maximum-size (2 MiB) file / randomized allocation stress | SKIP | The deterministic suite covers 70,000 bytes and disk-full recovery, not the maximum extent limit or randomized soak |

The persistence claim is specifically **cleanly stopped QEMU after an explicit successful filesystem/device flush, followed by UEFI reboot and exact content verification**. This is not a power-loss guarantee. The AHCI command was observed in QEMU; physical hardware behavior was not tested.

## Boot configuration matrix

`verify-regression.py` ran the established 16 M15 configurations with bounded QEMU/QMP timeouts: BIOS/UEFI, default/max CPU, SATA/no-SATA, SATA cold reboot, Linux/Native ABI fixtures and external fixture present/absent. All 16 configurations reported shell liveness, VCL readiness, kernel regressions, live root/idle/timer checks, process/fault/allocator checks and SATA image immutability where applicable. See `regression-matrix.json`; `results.json` is the aggregate M16 test report. SATA immutability runs use a sentinel image, while persistence uses the separate `persist-e2e-final.img` writable image.

## Reproduction

From the repository root, with the dependencies listed by the project build instructions installed:

```bash
timeout 120 make
timeout 120 make uefi drivers
# Default BIOS/no-SATA smoke boot (expected timeout after prompt):
timeout 25 qemu-system-x86_64 -m 128M -display none \
  -serial file:milestone16-artifacts/final-default-nosata-serial.log \
  -no-reboot -no-shutdown \
  -drive format=raw,file=build/veyos.img,index=0,media=disk,snapshot=on
# Builds the diagnostic ISO (never run make flash):
timeout 90 bash milestone16-artifacts/build-iso.sh
# Full M15 regression matrix, bounded; image is a disposable sentinel created by this harness:
timeout 600 python3 milestone16-artifacts/verify-regression.py
# End-to-end persistence test creates a NEW disposable image; refuses to overwrite an existing path:
timeout 180 env VEYOS_M16_DISK=milestone16-artifacts/persist-repro-new.img \
  python3 milestone16-artifacts/persistence-test.py
```

The persistence test requires the diagnostic kernel feature and fw_cfg token supplied by its script; it seeds only a newly created blank QEMU image. Never point `VEYOS_M16_DISK` at physical storage or an existing disk image. Do not run the feature against an image that contains data.

## Remaining limitations and recommended M17

VDFS v1 has fixed geometry, a bounded direct-extent array and no journal. Multi-step writes/metadata changes are not atomic against a device I/O failure; rollback is guaranteed for tested allocation failures before data mutation, not arbitrary partial disk writes. Metadata is validated at mount, but the current VFS mount-per-operation design repeats validation and is expensive. Directory semantic edge cases, full `rmdir`/unlink failure atomicity, data-vs-metadata ordering under sudden power loss, and host/device flush guarantees need broader tests. `fdatasync` currently has the same full-device behavior as `fsync`. The persistence fixture tests a deterministic seed set and a userspace-created file, not arbitrary workloads. No real hardware, SMP, power-failure, long soak or broad hostile-image fuzz testing was done.

Recommended M17: introduce a mounted filesystem lifetime/cache with explicit ownership, then design a versioned journal or copy-on-write transaction protocol only after a compatibility proposal; add block-device fault injection and property/fuzz tests for VDFS metadata and operation rollback. Keep crash consistency separate from clean-reboot persistence claims.

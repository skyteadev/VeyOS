# Milestone 17: VDFS Fault Injection, Crash Consistency & Safe Recovery

Date: 2026-11-15. Status: **implemented with limits**. The v1 disk layout is unchanged. M17 does not add journaling, transactional updates, automatic repair, or a sudden-power-loss durability guarantee.

## Guarantees and limits

VDFS has no filesystem data cache: data and metadata operations are submitted directly to `BlockDevice`. This does not mean the media is nonvolatile on completion; AHCI drives may have a write cache. `sync`, `fsync`, and `fdatasync` currently flush the whole filesystem/device. The call returns success only after VDFS writes succeed and the block device's flush returns success. AHCI issues ATA FLUSH CACHE when IDENTIFY says the enabled write cache needs it and supports the command. Clean reboot persistence was verified on QEMU's disposable AHCI image. This is evidence for that emulated path, not a general physical-device guarantee.

VDFS v1 writes metadata in multiple block operations and has no journal or atomic commit record. A successful write syscall alone is not a durability boundary. A crash during create, overwrite, append, truncate, mkdir, or delete may leave an operation partially applied. VFS avoids marking the filesystem clean after I/O or corruption errors. Mount rejects a dirty filesystem with `RecoveryRequired`; no replay, writeable degraded mount, automatic repair, or formatting is attempted. A dirty/rejected filesystem may require offline recovery from a copy or backup.

The operation-boundary simulator validates this reject-on-dirty policy and the unmount ordering. It models whole block-operation completion, not controller cache reordering, torn sectors, a power cut during a block write, or real device reset. Therefore it cannot prove sudden power-loss consistency or atomicity. Partial block operations are unsupported by `BlockDevice`'s whole-operation `Result` contract.

## Changes

- Added opt-in/test-only deterministic `FaultInjectDevice`: operation trace, read/write/flush failures by operation number or LBA, bounded delay, and a poisoned simulated-power-loss state. It is absent from normal kernel builds unless `m17-vdfs-fault-injection` is explicitly enabled.
- VDFS mount rejects the persisted dirty marker. Metadata graph validation now requires a valid root, exactly one valid `.` and `..` per directory, unique names, no directory cycles/aliases, no file aliases, and reachability of all allocated inodes. All scratch vector growth is fallible.
- VFS logs dirty/corrupt mount rejection to serial and does not unmount/mark clean after storage or corruption errors. Shell diagnostics no longer recommend formatting rejected/corrupt media.
- Added a host harness that compiles the actual kernel block/VDFS modules against a deterministic memory block device. It covers I/O/flush error propagation, seeded random offsets, operation-boundary crashes, and unmount flush cuts.
- Added `tools/vdfs_check.py`, a read-only VDFS v1 checker with JSON output and file SHA-256 values. It validates format/version/geometry/checksums, bitmap counters, inode and extent bounds/ownership, directory targets, names, graph reachability, and dirty state. It never repairs or writes its input.
- Added M17 `make` targets and an isolated BIOS-seed → UEFI-remount persistence test. The test refuses an existing output image and creates only its own 64 MiB disposable disk.

No on-disk structure, version, or compatibility behavior was changed. Userland `fsync`/`fdatasync` checks exercise existing syscall routes; both currently have whole-device flush semantics.

## Verification

All reported tests below are recorded in `milestone17-artifacts/results.json`, `acceptance.json`, `fault-matrix.json`, `crash-consistency.json`, and `fsck-results.json`. Raw logs and QEMU state are kept alongside them.

| Test | Result | Evidence |
|---|---|---|
| Final normal BIOS/UEFI/drivers build | PASS | `final-build.log` |
| Explicit `m17-vdfs-fault-injection` kernel feature check | PASS | `fault-feature-check.log`; feature-gated implementation compiles; normal build omits the module |
| M17 host VDFS/fault harness | PASS | 10 Rust tests, `host-tests.log` |
| Synthetic consistency-checker tests | PASS | 5 tests, including 256 seeded header mutations; `checker-tests.log` |
| Existing M16 image inspected read-only | PASS | `fsck-valid-m16-readonly.json`; 16 reachable live inodes, 35 owned blocks |
| Crash cuts for create/overwrite/append/truncate/mkdir/delete | PASS | Each operation boundary safely returned an error or remounted as dirty/rejected; counts in `crash-consistency.json` |
| Unmount metadata/flush/clean-marker cuts | PASS | 3 dirty images rejected; 2 structurally validated clean images accepted under whole-block model |
| BIOS seed → clean QMP stop → UEFI reboot/remount | PASS | `persistence-e2e.json`, two serial logs, `fsck-valid.json`; 3 seeded files/78,210 bytes and exact fsync/fdatasync file hashes |
| 16-profile M12–M16 matrix | PASS, 16/16 | `regression-matrix.json`, per-profile state/logs, sentinel SHA-256 |
| Host checker timing | PASS | `benchmarks.json`: 5 full checks of the 64 MiB persistence image; host `perf_counter_ns`, mean/min/max recorded |
| Real sudden power cut, torn write, physical AHCI error injection | SKIP | Not supported by the memory-device model; no physical disks used |
| Partial block operation | SKIP | BlockDevice has no partial-completion return contract |
| Full VDFS throughput/fsync latency on physical storage | SKIP | No representative physical hardware benchmark in this environment |

The persistence image is distinct from the SATA sentinel. The M17 regression harness creates `milestone17-artifacts/disposable-sata.img`; its full-image digest is checked before/after SATA boots. The M16 persistence source image is only opened read-only by the checker.

## Reproduction

From the repository root, with the normal dependencies installed:

```sh
timeout 180 make all uefi drivers
timeout 90 make m17-host-tests
python3 tools/vdfs_check.py milestone16-artifacts/persist-e2e-final.img
VEYOS_M17_DISK=persist-repro-20261115.img timeout 300 make m17-qemu-persistence
timeout 900 python3 milestone17-artifacts/verify-regression.py
python3 tools/bench_vdfs_check.py milestone17-artifacts/persist-e2e.img \
  milestone17-artifacts/benchmarks-repro.json --samples 5
```

`m17-qemu-persistence` is explicitly diagnostic and uses `m16-vdfs-persistence-test` plus a fw_cfg token. Its script refuses to overwrite an existing output image. Do not pass a physical disk or valuable existing image to any test. No `make flash` command is used.

## Remaining risks and M18

- No journal/COW transaction protocol; dirty images are rejected, not recovered.
- A successful device flush is bounded by that device/emulator's documented semantics; power loss and real AHCI behavior are untested.
- The fault wrapper cannot model torn writes, reordering, DMA failure, or interrupting a command mid-block.
- The checker is an independent host parser with synthetic corruption tests, not a formal proof or a repair tool.
- `fdatasync` currently flushes all device metadata too, same as `fsync`.
- Mount-per-operation validation adds cost; no production workload throughput benchmark is claimed.
- Large hostile-image fuzz campaigns, physical hardware, SMP concurrent filesystem mutation, and long soak testing remain undone.

Recommended M18: design a versioned journal or copy-on-write commit protocol with a compatibility/migration proposal, then test replay/recovery against an emulator that can model cache persistence, reordered writes, torn writes, and reset boundaries. Keep automatic repair disabled until that recovery protocol has independently validated invariants.

# Milestone 18 — VDFS Transactional Metadata Journaling

**Status: PASS_WITH_LIMITATIONS under the declared QEMU and host fault model.**
The bounded V2 redo protocol, recovery, host crash matrix, clean cross-firmware
persistence, abrupt QEMU commit/replay case, and 16-configuration M12–M16
regression passed. This does not establish universal hardware power-loss
durability.

## Initial audit

V1 had a checksummed superblock, bitmap, inode table and extent-based file data,
but no journal. M17 rejected a dirty V1 image because replay was impossible.
The storage path ends in AHCI ATA writes and `FLUSH CACHE EXT` when the drive
reports support. Successful flush is the only available ordering boundary.
There was no compatible reserved V1 region suitable for a safely interpretable
journal; reusing V1 reserved fields would not safely establish old-image
semantics. M18 therefore adds an explicit V2 format version and never upgrades
an existing image in place.

The transaction implementation stages whole 4 KiB block after-images. It
flushes journal records before the commit marker, flushes the commit marker
before touching home locations, and only reclaims records after home writes and
an alternating checkpoint are flushed. Recovery validates all entries before
replay and replays committed transactions idempotently.

## Changes

- Added the bounded redo journal and V2 `JournaledDevice` adapter.
- Added strict V2 geometry/version checks and a blank-device-only
  `Vdfs::format_journaled()`; V1 formatting and layout remain unchanged.
- Routed V2 filesystem writes through staged journal after-images, including
  file data, so a bounded transaction cannot publish size/allocation metadata
  without the associated file block.
- Added sequence, record, header, commit, payload, and checkpoint checksums;
  duplicate commit tuple; legal home-block range validation; unique target
  validation; replay and checkpoint flush ordering.
- VFS operation failures abort staged V2 writes. Oversized transaction returns
  no-space; there is no partial commit.
- Added explicit `vdfs format-v2` shell entry. It refuses nonblank devices.
- Added feature-gated diagnostic `m18crash` that returns after the durable
  commit flush and before home updates. The QEMU harness then sends SIGKILL.
- Extended the read-only host checker for V2 journal/checkpoint state and added
  a host runner. Added host durable-image crash tests and a bounded simulator
  microbenchmark.

Files changed for M18 include `kernel/src/vdfs/journal.rs`,
`kernel/src/vdfs/mod.rs`, `kernel/src/vdfs/superblock.rs`,
`kernel/src/vdfs/bitmap.rs`, `kernel/src/block.rs`, `kernel/src/vfs/mod.rs`,
`kernel/src/shell.rs`, `kernel/Cargo.toml`, `Makefile`, `README.md`,
`tools/vdfs_check.py`, `tools/test_vdfs_check.py`, `tools/vdfs_host_tests.rs`,
M18 host/QEMU scripts, this report, the journal design document, and M18 test
artifacts. The repository already contained uncommitted M12–G3.1 changes; those
were preserved.

Detailed byte layout and consistency assumptions are in
[JOURNAL_DESIGN.md](docs/vdfs/JOURNAL_DESIGN.md).

## Format and compatibility

| Format | Mount policy | Formatting policy |
|---|---|---|
| VDFS v1 | Existing clean V1 remains readable/writable with legacy semantics; dirty V1 is rejected | `format` retains V1 behavior |
| VDFS v2 | Validate, replay next committed transaction, validate metadata, then allow writes | `format-v2` only accepts a device whose every filesystem block reads as zero |

No V1 bytes are reinterpreted as a journal and no automatic migration exists.
The V2 formatter refuses nonblank media before writing. The formatter is a
destructive operation by design and is only exercised here on new disposable
QEMU images.

## Durability contract

The V2 durability boundary is the successful flush after the checksummed commit
block is written. Before this boundary, the transaction must not be replayed.
After it, replay applies every after-image. A successful filesystem sync waits
for journal commit, home update, checkpoint, and the required flushes. V2 data
blocks are included in the same bounded after-image set as metadata; M18 does
not claim an unbounded user-data journal. A single operation is limited to 30
distinct blocks (120 KiB). Larger operations fail rather than partially
committing.

This depends on the block device honoring flush ordering and durability. QEMU
reported ATA FLUSH CACHE EXT support in the recorded boot. A QEMU abrupt process
termination is useful evidence but not a physical power-cut qualification.
V1 keeps its old weaker semantics. There is no guarantee for arbitrary hardware
that lies about cache flushes, no general atomic rename, and no multi-operation
transaction API.

## Verification evidence

All tests below used the repo build and host toolchain in this workspace. QEMU
writable tests used newly created `milestone18-artifacts/m18-*.img` files only.

| Test | Result | Evidence |
|---|---|---|
| Rust host VDFS/journal suite | PASS, 19 tests | `host-tests.log` |
| Read-only checker unit tests | PASS, 6 tests | `checker-tests.log` |
| BIOS seed → UEFI clean reboot verification | PASS | `persistence-e2e-final3-20261115.json`, suffixed serial logs and fsck report |
| UEFI seed → BIOS clean reboot verification | PASS | `persistence-e2e-final3-20261115.json`, suffixed serial logs and fsck report |
| Abrupt SIGKILL after durable commit, BIOS → UEFI replay | PASS | `abrupt-replay-final3-20261115.json`, suffixed serial logs and fsck report |
| Legacy V1 image read-only inspection | PASS | `legacy-v1-fsck.json` |
| 16-case M12–M16 boot regression matrix | PASS, 16/16 | `regression-matrix.json`, per-case `*-state.json`; sentinel SHA-256 below |
| `cargo fmt --check` | FAIL (non-gating style check) | Reports formatting diffs across existing and edited modules; broad repo-wide formatting was left unapplied to avoid unrelated churn. New `journal.rs` was formatted separately. |
| Real hardware sudden-power-loss test | SKIP | No physical power-cut fixture; no physical disk accessed |
| QEMU fault at every individual AHCI command boundary | SKIP | The complete storage operation cut matrix is host-modeled; QEMU hook covers durable-commit-before-home boundary |
| V2 crash cuts for every individual mutation/fsync/fdatasync/unmount path | SKIP | Create plus generic transaction boundaries passed; remaining per-operation combinations were not enumerated |
| QEMU interruption during replay followed by another QEMU recovery | SKIP | Repeated interrupted replay passed in host durable-image tests; QEMU injection covers commit-before-home |

Aggregate machine-readable totals are **47 PASS, 1 FAIL, 5 SKIP**. The single
FAIL is the non-gating repository-wide `cargo fmt --check`; all executed
kernel, host, checker, persistence, replay and regression tests passed. The
SKIPs cover the full per-mutation crash cross-product, QEMU replay
interruption/retry, physical power-cut qualification, QEMU injection at every
AHCI command, and calibrated QEMU/AHCI performance measurement.

The host suite exercises durable-image reopen across ten journal storage
operation boundaries, failure propagation, torn commit and payload rejection,
repeated recovery, and a second recovery after an interrupted checkpoint. The
filesystem create operation matrix reopens image bytes from durable storage;
pre-commit cuts remain absent and durable commits replay. The actual QEMU crash
case records `[M18] DURABLE_COMMIT_CRASH_POINT_REACHED`, kills QEMU without a
guest shutdown, then observes `[VDFS-JOURNAL] replay complete` and verifies the
file SHA-256 using the read-only checker.

The full matrix used BIOS and UEFI, default and maximum CPU profiles, SATA and
no SATA, reboot cases, and external ELF present/absent. The newly created
64 MiB sentinel SATA image hash stayed
`e4a086fd9edf1890b075a67fa583b1c5f029fa6366e311529392acaafa91f748` before and
after all cases. The simple host `DurableDisk` benchmark measured 40 in-memory
simulated transactions. It is not device latency: values are in
`milestone18-artifacts/benchmarks.json`; QEMU/AHCI transaction latency and
throughput remain SKIP because no calibrated guest benchmark was added.

## Reproduction

```sh
make all uefi drivers
make m18-host-tests
python3 -m unittest tools/test_vdfs_check.py -v
M18_RUN_ID=m18-repro-unique make m18-qemu-persistence
M18_RUN_ID=m18-crash-unique make m18-qemu-crash-replay
timeout 900 python3 milestone18-artifacts/verify-regression.py
python3 tools/vdfs_check.py milestone18-artifacts/m18-bios-seeded-final3-20261115.img
python3 tools/vdfs_check.py milestone18-artifacts/m18-uefi-seeded-final3-20261115.img
```

Both QEMU scripts create new images with exclusive-create/refuse-overwrite
behavior; choose a fresh `M18_RUN_ID` for every run. The verified crash image is
`milestone18-artifacts/m18-abrupt-replay-final3-20261115.img`. It intentionally
uses SIGKILL after the commit marker and a separate UEFI boot to recover. The
16-configuration runner is `milestone18-artifacts/verify-regression.py` and
creates a separate sentinel at `milestone18-artifacts/disposable-sata.img`.
Do not replace these paths with physical devices.

## Remaining risks and M19 recommendation

- QEMU's emulated cache and ATA FLUSH behavior do not represent every physical
  device. Power-loss durability remains conditional and unqualified.
- The record cap can reject larger single operations; implement chunked VFS
  transactions only with a clear visibility contract.
- The format has CRC32 integrity checks, not authentication.
- No online migration from V1 exists.
- The legacy V1 write path remains non-journaled.

Recommended M19: run and automate the full regression matrix against both clean
V1 and explicit V2 images, add QEMU reset/recovery repetition and larger
operation boundary tests, then design (before coding) a safe V1 migration and
multi-transaction large-file semantics. Keep hardware power-cut qualification
separate from software crash tests.

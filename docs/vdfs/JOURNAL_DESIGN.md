# VDFS v2 metadata and data redo journal

## Scope and format compatibility

VDFS v1 keeps its original 4 KiB superblock, bitmap, inode table, extents, and
directory-entry layouts. Its formatter and mutation behavior remain unchanged;
an unclean v1 image is rejected because it has no replay data. M18 does not
upgrade v1 images in place.

VDFS v2 uses the same 4096-byte superblock structure and checksum coverage, with
`version = 2`, `VDFS_FEAT_JOURNAL`, and the existing journal geometry fields.
The v2 formatter only accepts an entirely zeroed device, after reading every
filesystem block. It refuses nonblank disks without writing. There is no
migration command. `vdfs format-v2` is an explicit destructive format command
and must only be used with a new, disposable disk.

For the current 64 MiB QEMU image, block layout is:

| Blocks | Purpose |
|---|---|
| 0 | Reserved |
| 1 | Superblock |
| 2–3 | Allocation bitmap |
| 4–35 | Inode table |
| 36–99 | 64-block redo journal |
| 100 onward | File and directory data |

The superblock checksum covers its fixed metadata prefix. Journal blocks have
their own checksums. Inodes and directory entries retain their v1 structures.

## Transaction model

M18 uses a bounded redo log with full-block after-images. Every filesystem
block written during one V2 transaction, including user file data, is staged in
memory and represented by one descriptor block and one payload block. The
maximum is 30 distinct blocks per transaction (120 KiB); exceeding this limit
fails with no-space and does not commit the staged operation. There is no
partial-commit fallback.

Each transaction has a monotonically increasing 64-bit sequence. A record
stores the sequence, ordinal, home block, payload CRC32, and record CRC32. The
header stores sequence, record count, aggregate record checksum, and header
checksum. The commit block duplicates the commit tuple at the start and end of
the block; both copies and their checksums must validate. Two alternating
checkpoint blocks carry sequence and checksum.

Commit ordering is:

1. Write record descriptors, payload blocks, and transaction header.
2. Flush. The journal body must be durable before a commit is issued.
3. Write the commit block.
4. Flush. A successful return from this flush is the transaction commit point.
5. Write home after-images and flush them.
6. Write the alternating checkpoint and flush it.
7. Reuse the journal only after checkpoint durability.

Before step 4, failure is an uncommitted operation. After step 4, recovery
replays the transaction even if the caller did not receive success. Applying
the same after-images repeatedly is idempotent. A checkpointed transaction is
not replayed again. The fixed journal does not wrap records as a ring; its
record area is reused for the next sequence only after checkpoint completion.

## Storage assumptions and guarantees

The required storage contract is that `BlockDevice::flush` returns success
only after all earlier writes are durable and ordered before later writes. The
AHCI driver issues ATA FLUSH CACHE EXT when IDENTIFY reports support and returns
flush errors. QEMU reported the command as supported during the recorded test.
M18 does not assume a 4 KiB write is atomic. Torn record, header, commit, or
checkpoint blocks are detected by checksums and duplicated commit fields under
the modeled fault cases.

These guarantees are conditional on the device honoring flush semantics and
the reported cache behavior. QEMU SIGKILL tests demonstrate process/emulator
termination and replay in this environment; they do not prove durability on
every physical controller or against arbitrary power loss.

V2 journals data and metadata together for each bounded transaction. This is
not a claim of an unbounded data journal. Successful `fsync`/`fdatasync` in the
supported V2 path commits staged blocks and waits for the block flush. Errors
from writes and required flushes propagate. Legacy V1 keeps its prior semantics
and does not gain M18 crash recovery or a power-loss guarantee.

No atomic rename API, general transaction API, or multi-transaction atomicity
is claimed. Large writes spanning more than 30 distinct blocks must be split by
the caller into bounded commits; an individual VFS operation that exceeds the
limit returns failure and its staged changes are discarded. This limit and the
lack of persistent ordered-write barriers beyond flush are deliberate.

## Recovery

Mount validates the superblock against device bounds, reads the checkpoint and
commit blocks, and accepts only the next sequence as an outstanding committed
transaction. It validates record count, sequence, ordinals, checksums, unique
targets, target ranges, and payload checksums before writing any home block.
Incomplete or uncommitted records are ignored only when a valid checkpoint
proves they are older than the checkpoint; ambiguous or corrupt journal state
rejects the mount. Recovery flushes replayed home blocks before checkpointing.
If interrupted, the old commit remains available and replay can be retried.

Recovery does not format, repair speculatively, or write unrelated regions.
Mount performs the normal metadata consistency validation after replay and only
then opens a writable transaction. The host checker is read-only and reports
outstanding journal work; it never replays or repairs an image.

## Limitations

- No journal format migration or automatic V1 upgrade.
- Current test geometry uses 64 journal blocks, with 30 records per operation.
- CRC32 detects accidental corruption but is not cryptographic authentication.
- No checksummed inode or directory-entry format change.
- No IOMMU/DMA isolation, hardware power-cut qualification, or journaling on V1.
- M18 does not promise atomic multi-file updates, atomic rename, or arbitrary
  power-loss behavior outside the stated flush model.

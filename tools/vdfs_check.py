#!/usr/bin/env python3
"""Read-only VDFS v1 consistency checker. Never repairs or writes the image."""
import argparse
import hashlib
import json
import mmap
import os
import struct
import sys
import zlib

BLOCK = 4096
MAGIC = 0x53464456
VERSION = 1
JOURNALED_VERSION = 2
JOURNAL_BLOCKS_MAX = 64
MAX_NAME = 54
INODES = 512
EXTENTS = 8


def u16(buf, off):
    return struct.unpack_from("<H", buf, off)[0]


def u32(buf, off):
    return struct.unpack_from("<I", buf, off)[0]


def u64(buf, off):
    return struct.unpack_from("<Q", buf, off)[0]


def inspect_journal(data, start, blocks, total, fail):
    if blocks == 0:
        return {"version": None, "state": "legacy_none", "checkpoint": 0,
                "outstanding_transactions": 0}

    def block(index):
        offset = index * BLOCK
        return memoryview(data)[offset:offset + BLOCK]

    checks = []
    invalid = False
    for slot in range(2):
        raw = block(start + blocks - 2 + slot)
        if not any(raw):
            checks.append(None)
            continue
        seq = u64(raw, 16)
        valid = (bytes(raw[:4]) == b"VJP2" and u32(raw, 4) == 1
                 and u64(raw, 8) == seq and u32(raw, 24) == (zlib.crc32(raw[:24]) & 0xffffffff))
        checks.append(seq if valid else None)
        invalid |= not valid
    valid_checks = [seq for seq in checks if seq is not None]
    checkpoint = max(valid_checks, default=0)
    commit = block(start + blocks - 3)
    header = block(start)
    if not any(commit):
        if invalid or checkpoint:
            fail("journal_checkpoint_without_commit", "checkpoint/commit state is ambiguous")
            return {"version": 1, "state": "corrupt", "checkpoint": checkpoint,
                    "outstanding_transactions": 0}
        if any(header):
            fail("journal_header_without_commit", "uncommitted records must not alter home metadata")
        return {"version": 1, "state": "empty", "checkpoint": 0,
                "outstanding_transactions": 0}

    tail = BLOCK - 36
    commit_valid = (bytes(commit[:4]) == b"VJC2" and u32(commit, 4) == 1
                    and u32(commit, 28) == (zlib.crc32(commit[:28]) & 0xffffffff)
                    and bytes(commit[tail:tail + 4]) == b"VJC2"
                    and u32(commit, tail + 4) == 1
                    and u64(commit, tail + 8) == u64(commit, 8)
                    and u32(commit, tail + 16) == u32(commit, 16)
                    and u32(commit, tail + 20) == u32(commit, 20)
                    and u32(commit, tail + 24) == u32(commit, 24)
                    and u32(commit, tail + 28) == u32(commit, 28)
                    and u32(commit, tail + 32) == (zlib.crc32(commit[tail:tail + 32]) & 0xffffffff))
    if not commit_valid:
        fail("journal_commit_checksum", "invalid/torn commit block")
        return {"version": 1, "state": "corrupt", "checkpoint": checkpoint,
                "outstanding_transactions": 0}

    seq, count, header_crc, records_crc = u64(commit, 8), u32(commit, 16), u32(commit, 20), u32(commit, 24)
    if seq <= checkpoint:
        return {"version": 1, "state": "checkpointed", "checkpoint": checkpoint,
                "commit_sequence": seq, "records": count,
                "outstanding_transactions": 0, "record_targets": []}
    header_valid = (bytes(header[:4]) == b"VJH2" and u32(header, 4) == 1
                    and u64(header, 8) == seq and u32(header, 16) == count
                    and u32(header, 20) == records_crc
                    and u32(header, 24) == (zlib.crc32(header[:24]) & 0xffffffff)
                    and u32(header, 24) == header_crc)
    max_records = (blocks - 4) // 2
    if not header_valid or count == 0 or count > max_records:
        fail("journal_header", "invalid transaction header/count/checksum")
        return {"version": 1, "state": "corrupt", "checkpoint": checkpoint,
                "outstanding_transactions": 0}

    aggregate = bytearray()
    targets = set()
    for index in range(count):
        record = block(start + 1 + 2 * index)
        payload = block(start + 2 + 2 * index)
        target = u64(record, 20)
        payload_crc = u32(record, 28)
        valid_record = (bytes(record[:4]) == b"VJR2" and u32(record, 4) == 1
                        and u64(record, 8) == seq and u32(record, 16) == index
                        and u32(record, 32) == (zlib.crc32(record[:32]) & 0xffffffff)
                        and (zlib.crc32(payload) & 0xffffffff) == payload_crc)
        if (not valid_record or target >= total or start <= target < start + blocks
                or not (target == 1 or 2 <= target < 36 or target >= u64(data, BLOCK + 72))
                or target in targets):
            fail("journal_record", f"invalid record {index}, target={target}")
            continue
        targets.add(target)
        aggregate.extend(struct.pack("<QI", target, payload_crc))
    if (zlib.crc32(aggregate) & 0xffffffff) != records_crc:
        fail("journal_records_checksum", "record aggregate checksum mismatch")
    if seq > checkpoint + 1 or seq == 0:
        fail("journal_sequence", f"commit={seq}, checkpoint={checkpoint}")
    state = "committed_needs_replay"
    return {"version": 1, "state": state, "checkpoint": checkpoint,
            "commit_sequence": seq, "records": count,
            "outstanding_transactions": 1,
            "record_targets": sorted(targets)}


def check_image(data):
    errors = []
    warnings = []
    report = {"format": "VDFS", "version": None, "status": "corrupt", "errors": errors,
              "warnings": warnings, "counts": {}}

    def fail(code, detail):
        errors.append({"code": code, "detail": detail})

    if len(data) < 2 * BLOCK:
        fail("image_too_small", "Need at least blocks 0 and 1")
        return report
    sb = memoryview(data)[BLOCK:2 * BLOCK]
    magic, version, block_size = u32(sb, 0), u32(sb, 4), u32(sb, 8)
    report["version"] = version
    if magic != MAGIC:
        fail("bad_magic", f"0x{magic:08x}")
        return report
    if version not in (VERSION, JOURNALED_VERSION):
        report["status"] = "unsupported"
        fail("unsupported_version", str(version))
        return report
    if block_size != BLOCK:
        fail("bad_block_size", str(block_size))
        return report
    expected_crc = zlib.crc32(sb[:128]) & 0xffffffff
    if u32(sb, 128) != expected_crc:
        fail("superblock_checksum", "CRC32 mismatch")
        return report

    total = u64(sb, 16)
    free_blocks = u64(sb, 24)
    bitmap_start, bitmap_blocks = u64(sb, 32), u32(sb, 40)
    inode_start, inode_blocks, inode_count, free_inodes = (
        u64(sb, 48), u32(sb, 56), u32(sb, 60), u32(sb, 64)
    )
    data_start = u64(sb, 72)
    root = u32(sb, 80)
    state = u32(sb, 84)
    journal_start, journal_blocks = u64(sb, 96), u32(sb, 104)
    flags = u32(sb, 108)
    report["geometry"] = {"total_blocks": total, "bitmap_start": bitmap_start,
                          "bitmap_blocks": bitmap_blocks, "inode_start": inode_start,
                          "inode_blocks": inode_blocks, "inode_count": inode_count,
                          "data_start": data_start, "root_inode": root, "state": state,
                          "journal_start": journal_start, "journal_blocks": journal_blocks}
    if total > len(data) // BLOCK or total < 64 or total > bitmap_blocks * BLOCK * 8:
        fail("disk_bounds", f"filesystem blocks {total}, image blocks {len(data) // BLOCK}")
    if (bitmap_start, bitmap_blocks, inode_start, inode_blocks, inode_count) != (2, 2, 4, 32, 512):
        fail("unsupported_geometry", "VDFS v1 geometry differs from the implemented 2/32/512 layout")
    if version == VERSION and (journal_start != 0 or journal_blocks != 0 or flags & 0x4):
        fail("v1_journal_fields", "legacy v1 must not claim journal support")
    if version == JOURNALED_VERSION and (
        journal_blocks < 8 or journal_blocks > JOURNAL_BLOCKS_MAX
        or journal_start < max(bitmap_start + bitmap_blocks, inode_start + inode_blocks)
        or journal_start + journal_blocks != data_start or not flags & 0x4
    ):
        fail("journal_geometry", "invalid v2 journal bounds or feature flag")
    if data_start < max(bitmap_start + bitmap_blocks, inode_start + inode_blocks) or data_start >= total:
        fail("data_region_bounds", str(data_start))
    if root == 0 or root > inode_count or free_blocks > total or free_inodes > inode_count:
        fail("superblock_counter_or_root", "Invalid root or allocation counters")
    if flags & ~0x7 or not flags & 0x1:
        fail("unsupported_features", f"0x{flags:x}")
    if state != 1:
        report["status"] = "needs_recovery"
        warnings.append({"code": "dirty_filesystem",
                         "detail": "dirty state requires journal replay or legacy v1 rejection"})

    if errors:
        return report
    journal_report = inspect_journal(data, journal_start, journal_blocks, total, fail)
    report["journal"] = journal_report
    if errors:
        report["status"] = "corrupt"
        return report
    bitmap = memoryview(data)[bitmap_start * BLOCK:(bitmap_start + bitmap_blocks) * BLOCK]
    if len(bitmap) != bitmap_blocks * BLOCK:
        fail("bitmap_bounds", "Truncated bitmap")
        return report
    allocated = [bool(bitmap[b // 8] & (1 << (b % 8))) for b in range(total)]
    for b in range(data_start):
        if not allocated[b]:
            fail("reserved_block_free", str(b))
            break
    counted_free = sum(not allocated[b] for b in range(data_start, total))
    if counted_free != free_blocks:
        fail("free_block_count", f"superblock={free_blocks}, bitmap={counted_free}")

    live = {}
    owner = {}
    counted_free_inodes = 0
    inode_base = inode_start * BLOCK
    for ino in range(1, inode_count + 1):
        raw = memoryview(data)[inode_base + (ino - 1) * 256:inode_base + ino * 256]
        kind = u16(raw, 4)
        stored_ino = u32(raw, 0)
        if kind == 0:
            counted_free_inodes += 1
            if stored_ino not in (0, ino):
                fail("free_inode_identity", str(ino))
            continue
        if stored_ino != ino or kind not in (1, 2):
            fail("invalid_inode", str(ino))
            continue
        if u32(raw, 128) != zlib.crc32(raw[:128]) & 0xffffffff:
            fail("inode_checksum", str(ino))
            continue
        if u64(raw, 120) != 0:
            fail("unsupported_indirect_extent", str(ino))
        size, blocks = u64(raw, 16), u64(raw, 24)
        ranges = []
        extent_blocks = 0
        empty_seen = False
        for i in range(EXTENTS):
            start, count = struct.unpack_from("<II", raw, 56 + i * 8)
            if count == 0:
                empty_seen = True
                if start != 0:
                    fail("noncanonical_empty_extent", f"inode={ino}, extent={i}")
                continue
            if empty_seen:
                fail("extent_after_empty", f"inode={ino}, extent={i}")
            end = start + count
            if start < data_start or end < start or end > total:
                fail("extent_bounds", f"inode={ino}, [{start},{end})")
                continue
            ranges.append((start, end))
            extent_blocks += count
            for block_no in range(start, end):
                if block_no in owner:
                    fail("duplicate_block_owner", f"block={block_no}, inodes={owner[block_no]},{ino}")
                owner[block_no] = ino
                if not allocated[block_no]:
                    fail("extent_bitmap_free", f"inode={ino}, block={block_no}")
        if extent_blocks != blocks:
            fail("inode_block_count", f"inode={ino}, inode={blocks}, extents={extent_blocks}")
        if size > blocks * BLOCK or (kind == 2 and (size % BLOCK or size == 0)):
            fail("inode_size_bounds", f"inode={ino}, size={size}, blocks={blocks}")
        live[ino] = {"type": kind, "size": size, "extents": ranges}

    if counted_free_inodes != free_inodes:
        fail("free_inode_count", f"superblock={free_inodes}, table={counted_free_inodes}")
    for block_no in range(data_start, total):
        if allocated[block_no] != (block_no in owner):
            fail("bitmap_ownership_mismatch", str(block_no))
            break

    dirs = {}
    for ino, inode in live.items():
        if inode["type"] != 2:
            continue
        entries = []
        names = set()
        for start, end in inode["extents"]:
            for block_no in range(start, end):
                block = memoryview(data)[block_no * BLOCK:(block_no + 1) * BLOCK]
                for slot in range(BLOCK // 64):
                    off = slot * 64
                    target = u32(block, off)
                    if target == 0:
                        continue
                    kind, length = block[off + 4], block[off + 5]
                    if length == 0 or length > MAX_NAME:
                        fail("directory_name_length", f"dir={ino}, slot={slot}, length={length}")
                        continue
                    name_raw = bytes(block[off + 6:off + 6 + length])
                    if b"\0" in name_raw or b"/" in name_raw:
                        fail("directory_name_bytes", f"dir={ino}, slot={slot}")
                    try:
                        name = name_raw.decode("utf-8")
                    except UnicodeDecodeError:
                        fail("directory_name_utf8", f"dir={ino}, slot={slot}")
                        continue
                    if name in names:
                        fail("duplicate_directory_name", f"dir={ino}, name={name!r}")
                    names.add(name)
                    target_inode = live.get(target)
                    if target_inode is None or target_inode["type"] != kind:
                        fail("directory_target", f"dir={ino}, name={name!r}, ino={target}, type={kind}")
                    entries.append((name, target))
        dirs[ino] = entries

    if live.get(root, {}).get("type") != 2:
        fail("root_not_directory", str(root))
    parents = {root: root}
    seen_files = set()
    pending = [root]
    while pending:
        current = pending.pop()
        entries = dirs.get(current, [])
        dot = [target for name, target in entries if name == "."]
        dotdot = [target for name, target in entries if name == ".."]
        if dot != [current]:
            fail("directory_dot", str(current))
        if dotdot != [parents[current]]:
            fail("directory_dotdot", f"dir={current}, expected={parents[current]}")
        for name, target in entries:
            if name in (".", "..") or target not in live:
                continue
            if live[target]["type"] == 2:
                if target in parents:
                    fail("directory_cycle_or_alias", f"parent={current}, child={target}")
                else:
                    parents[target] = current
                    pending.append(target)
            else:
                if target in seen_files:
                    fail("file_alias", str(target))
                seen_files.add(target)
    reachable = set(parents) | seen_files
    for ino in live:
        if ino not in reachable:
            fail("unreachable_inode", str(ino))

    files = []
    paths = [(root, "")]
    while paths:
        dir_ino, parent_path = paths.pop()
        for name, target in dirs.get(dir_ino, []):
            if name in (".", "..") or target not in live:
                continue
            path = parent_path + "/" + name
            inode = live[target]
            if inode["type"] == 2:
                paths.append((target, path))
                continue
            digest = hashlib.sha256()
            remaining = inode["size"]
            for start, end in inode["extents"]:
                for block_no in range(start, end):
                    if remaining == 0:
                        break
                    count = min(BLOCK, remaining)
                    digest.update(memoryview(data)[block_no * BLOCK:block_no * BLOCK + count])
                    remaining -= count
                if remaining == 0:
                    break
            if remaining:
                fail("file_data_extent_short", f"inode={target}, missing={remaining}")
            files.append({"path": path, "inode": target, "size": inode["size"],
                          "sha256": digest.hexdigest()})
    files.sort(key=lambda file: file["path"])
    report["files"] = files
    report["counts"] = {"live_inodes": len(live), "free_inodes": counted_free_inodes,
                         "owned_blocks": len(owner), "free_blocks": counted_free,
                         "directories": len(dirs), "reachable_inodes": len(reachable)}
    if not errors:
        needs_replay = journal_report.get("outstanding_transactions", 0) > 0
        report["status"] = "needs_recovery" if state != 1 or needs_replay else "clean"
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", help="raw VDFS disk image; opened read-only")
    parser.add_argument("--json", dest="json_path", help="write report to a new JSON path")
    args = parser.parse_args()
    try:
        if not os.path.isfile(args.image):
            raise OSError("input image is not a regular file")
        with open(args.image, "rb") as image:
            with mmap.mmap(image.fileno(), 0, access=mmap.ACCESS_READ) as mapped:
                result = check_image(mapped)
        encoded = json.dumps(result, indent=2) + "\n"
        if args.json_path:
            with open(args.json_path, "x", encoding="utf-8") as dest:
                dest.write(encoded)
        else:
            sys.stdout.write(encoded)
        return 0 if result["status"] == "clean" else 1
    except (OSError, ValueError) as error:
        sys.stderr.write(f"vdfs_check: {error}\n")
        return 2


if __name__ == "__main__":
    raise SystemExit(main())

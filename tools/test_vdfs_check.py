import importlib.util
import pathlib
import random
import struct
import unittest
import zlib

SCRIPT = pathlib.Path(__file__).with_name("vdfs_check.py")
SPEC = importlib.util.spec_from_file_location("vdfs_check", SCRIPT)
checker = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(checker)


def inode(image, number, kind, block, size=4096):
    off = 4 * 4096 + (number - 1) * 256
    struct.pack_into("<IHHIIQQIIQQ", image, off, number, kind, 0o755, 0, 0,
                     size, 1, 2 if kind == 2 else 1, 0, 1, 1)
    struct.pack_into("<II", image, off + 56, block, 1)
    struct.pack_into("<I", image, off + 128, zlib.crc32(image[off:off + 128]) & 0xffffffff)


def dirent(block, slot, number, kind, name):
    struct.pack_into("<IBB54s4s", block, slot * 64, number, kind, len(name),
                     name.ljust(54, b"\0"), b"\0" * 4)


def valid_image():
    image = bytearray(64 * 4096)
    sb = 4096
    struct.pack_into("<IIII", image, sb, checker.MAGIC, 1, 4096, 0)
    struct.pack_into("<QQQ", image, sb + 16, 64, 17, 2)
    struct.pack_into("<II", image, sb + 40, 2, 0)
    struct.pack_into("<Q", image, sb + 48, 4)
    struct.pack_into("<IIII", image, sb + 56, 32, 512, 501, 0)
    struct.pack_into("<Q", image, sb + 72, 36)
    struct.pack_into("<IIII", image, sb + 80, 1, 1, 1, 0)
    struct.pack_into("<QII", image, sb + 96, 0, 0, 3)
    image[sb + 112:sb + 128] = b"M17-VDFS-TEST-01"
    struct.pack_into("<I", image, sb + 128, zlib.crc32(image[sb:sb + 128]) & 0xffffffff)
    bitmap = 2 * 4096
    for block in range(47):
        image[bitmap + block // 8] |= 1 << (block % 8)

    inode(image, 1, 2, 36)
    names = [b"core", b"apps", b"usrs", b"data", b"system", b"drivers", b"config", b"vault"]
    for number, name in enumerate(names, 2):
        inode(image, number, 2, 37 + number - 2)
    inode(image, 10, 2, 45)
    inode(image, 11, 1, 46, 4)

    root = memoryview(image)[36 * 4096:37 * 4096]
    dirent(root, 0, 1, 2, b".")
    dirent(root, 1, 1, 2, b"..")
    for slot, (number, name) in enumerate(zip(range(2, 10), names), 2):
        dirent(root, slot, number, 2, name)
    dirent(root, 10, 11, 1, b"file.bin")

    for number, parent, child_name in [(2, 1, None), (3, 1, None), (4, 1, b"guest"),
                                        (5, 1, None), (6, 1, None), (7, 1, None),
                                        (8, 1, None), (9, 1, None), (10, 4, None)]:
        block_no = 37 + number - 2 if number < 10 else 45
        data = memoryview(image)[block_no * 4096:(block_no + 1) * 4096]
        dirent(data, 0, number, 2, b".")
        dirent(data, 1, parent, 2, b"..")
        if child_name:
            dirent(data, 2, 10, 2, child_name)
    image[46 * 4096:46 * 4096 + 4] = b"data"
    return image


def fix_inode_crc(image, number):
    off = 4 * 4096 + (number - 1) * 256
    struct.pack_into("<I", image, off + 128, zlib.crc32(image[off:off + 128]) & 0xffffffff)


def fix_super_crc(image):
    off = 4096
    struct.pack_into("<I", image, off + 128, zlib.crc32(image[off:off + 128]) & 0xffffffff)


def journal_v2_image():
    image = bytearray(valid_image())
    image.extend(bytes(64 * 4096))
    sb = 4096
    struct.pack_into("<I", image, sb + 4, 2)
    struct.pack_into("<Q", image, sb + 16, 128)
    struct.pack_into("<Q", image, sb + 24, 17)
    struct.pack_into("<Q", image, sb + 72, 100)
    struct.pack_into("<QII", image, sb + 96, 36, 64, 7)
    bitmap = 2 * 4096
    for block in range(47, 111):
        image[bitmap + block // 8] |= 1 << (block % 8)
    for block in range(36, 47):
        old = bytes(image[block * 4096:(block + 1) * 4096])
        image[(block + 64) * 4096:(block + 65) * 4096] = old
        image[block * 4096:(block + 1) * 4096] = bytes(4096)
    for number in range(1, 12):
        off = 4 * 4096 + (number - 1) * 256
        start, count = struct.unpack_from("<II", image, off + 56)
        if count:
            struct.pack_into("<I", image, off + 56, start + 64)
            fix_inode_crc(image, number)
    fix_super_crc(image)
    return image


def add_valid_outstanding_transaction(image):
    start = 36
    seq, target, count = 1, 4, 1
    payload = bytes(image[target * 4096:(target + 1) * 4096])
    payload_crc = zlib.crc32(payload) & 0xffffffff
    aggregate = struct.pack("<QI", target, payload_crc)
    records_crc = zlib.crc32(aggregate) & 0xffffffff
    desc = bytearray(4096)
    desc[:4] = b"VJR2"
    struct.pack_into("<IQIQI", desc, 4, 1, seq, 0, target, payload_crc)
    struct.pack_into("<I", desc, 32, zlib.crc32(desc[:32]) & 0xffffffff)
    image[(start + 1) * 4096:(start + 2) * 4096] = desc
    image[(start + 2) * 4096:(start + 3) * 4096] = payload
    header = bytearray(4096)
    header[:4] = b"VJH2"
    struct.pack_into("<IQII", header, 4, 1, seq, count, records_crc)
    struct.pack_into("<I", header, 24, zlib.crc32(header[:24]) & 0xffffffff)
    image[start * 4096:(start + 1) * 4096] = header
    commit = bytearray(4096)
    commit[:4] = b"VJC2"
    struct.pack_into("<IQIII", commit, 4, 1, seq, count,
                     zlib.crc32(header[:24]) & 0xffffffff, records_crc)
    struct.pack_into("<I", commit, 28, zlib.crc32(commit[:28]) & 0xffffffff)
    tail = 4096 - 36
    commit[tail:tail + 4] = b"VJC2"
    struct.pack_into("<IQIIII", commit, tail + 4, 1, seq, count,
                     zlib.crc32(header[:24]) & 0xffffffff, records_crc,
                     zlib.crc32(commit[:28]) & 0xffffffff)
    struct.pack_into("<I", commit, tail + 32, zlib.crc32(commit[tail:tail + 32]) & 0xffffffff)
    image[(start + 61) * 4096:(start + 62) * 4096] = commit
    return image


class CheckerTests(unittest.TestCase):
    def test_valid_layout_and_directory_graph(self):
        result = checker.check_image(valid_image())
        self.assertEqual(result["status"], "clean", result["errors"])
        self.assertEqual(result["counts"]["live_inodes"], 11)

    def test_rejects_bad_checksum_and_unsupported_version(self):
        image = valid_image()
        image[4096 + 20] ^= 1
        self.assertIn("superblock_checksum", {e["code"] for e in checker.check_image(image)["errors"]})
        image = valid_image()
        struct.pack_into("<I", image, 4096 + 4, 9)
        fix_super_crc(image)
        self.assertEqual(checker.check_image(image)["status"], "unsupported")

    def test_rejects_extent_overlap_and_bounds(self):
        image = valid_image()
        inode_off = 4 * 4096 + 10 * 256
        struct.pack_into("<II", image, inode_off + 56, 36, 1)
        fix_inode_crc(image, 11)
        codes = {e["code"] for e in checker.check_image(image)["errors"]}
        self.assertIn("duplicate_block_owner", codes)
        image = valid_image()
        struct.pack_into("<II", image, inode_off + 56, 64, 1)
        fix_inode_crc(image, 11)
        self.assertIn("extent_bounds", {e["code"] for e in checker.check_image(image)["errors"]})

    def test_rejects_invalid_directory_target_bitmap_and_dirty_marker(self):
        image = valid_image()
        struct.pack_into("<I", image, 36 * 4096 + 10 * 64, 700)
        self.assertIn("directory_target", {e["code"] for e in checker.check_image(image)["errors"]})
        image = valid_image()
        image[2 * 4096 + 46 // 8] &= ~(1 << (46 % 8))
        self.assertIn("extent_bitmap_free", {e["code"] for e in checker.check_image(image)["errors"]})
        image = valid_image()
        struct.pack_into("<I", image, 4096 + 84, 2)
        fix_super_crc(image)
        self.assertEqual(checker.check_image(image)["status"], "needs_recovery")

    def test_seeded_header_mutations_are_rejected_without_exceptions(self):
        rng = random.Random(0x17D15C)
        clean = valid_image()
        for _ in range(256):
            image = bytearray(clean)
            offset = 4096 + rng.randrange(0, 128)
            image[offset] ^= 1 << rng.randrange(8)
            self.assertNotEqual(checker.check_image(image)["status"], "clean")

    def test_v2_layout_and_committed_journal_inspection(self):
        image = journal_v2_image()
        report = checker.check_image(image)
        self.assertEqual(report["status"], "clean", report["errors"])
        self.assertEqual(report["journal"]["state"], "empty")
        pending = add_valid_outstanding_transaction(image)
        report = checker.check_image(pending)
        self.assertEqual(report["status"], "needs_recovery", report["errors"])
        self.assertEqual(report["journal"]["outstanding_transactions"], 1)
        pending[(36 + 2) * 4096] ^= 1
        self.assertEqual(checker.check_image(pending)["status"], "corrupt")


if __name__ == "__main__":
    unittest.main()

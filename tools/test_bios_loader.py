import struct
import unittest
from pathlib import Path

from bios_loader import (
    HEADER_MAGIC,
    HEADER_SIZE,
    HEADER_STRUCT,
    MAX_KERNEL_BYTES,
    STAGE2_SECTORS,
    build_metadata,
    build_metadata_with_memory,
    image_sector_count,
    load_end,
    parse_metadata,
    range_is_usable,
    ranges_intersect,
    package_image,
    validate_disk_image,
    validate_entrypoint,
    page_table_covers,
    content_checksum,
)


class BiosLoaderContractTests(unittest.TestCase):
    def test_legacy_m19_builders_use_the_versioned_stage2_contract(self):
        root = Path(__file__).resolve().parents[1]
        for relative in (
            "milestone19.0-artifacts/build.py",
            "milestone19.1-artifacts/build.py",
        ):
            source = (root / relative).read_text()
            with self.subTest(builder=relative):
                self.assertIn("bootloader/stage2.asm", source)
                self.assertIn("tools/package_bios.py", source)
                self.assertNotIn("589_824", source)
                self.assertNotIn("image.truncate(1440 * 1024)", source)

    def test_sector_count_rounds_up_without_zero_or_overflow(self):
        self.assertEqual(image_sector_count(1), 1)
        self.assertEqual(image_sector_count(512), 1)
        self.assertEqual(image_sector_count(513), 2)
        with self.assertRaises(ValueError):
            image_sector_count(0)
        with self.assertRaises(ValueError):
            image_sector_count(MAX_KERNEL_BYTES + 1)

    def test_metadata_round_trip_and_checksum_rejection(self):
        metadata = build_metadata(2 * 1024 * 1024)
        self.assertEqual(len(metadata), HEADER_SIZE)
        parsed = parse_metadata(metadata)
        self.assertEqual(parsed.kernel_size, 2 * 1024 * 1024)
        self.assertEqual(parsed.memory_size, parsed.kernel_size)
        self.assertEqual(parsed.kernel_sectors, 4096)
        self.assertEqual(parsed.kernel_lba, 1 + STAGE2_SECTORS)
        corrupted = bytearray(metadata)
        corrupted[12] ^= 1
        with self.assertRaises(ValueError):
            parse_metadata(corrupted)

    def test_load_end_is_checked_against_capacity_and_u32(self):
        self.assertEqual(load_end(0x100000, MAX_KERNEL_BYTES), 0x1100000)
        with self.assertRaises(ValueError):
            load_end(0x100000, MAX_KERNEL_BYTES + 1)
        with self.assertRaises(ValueError):
            load_end(0xFFFFF000, 0x4000)

    def test_memory_footprint_covers_payload_bss_and_stays_below_stack(self):
        parsed = parse_metadata(build_metadata_with_memory(4096, 0, 8192))
        self.assertEqual(parsed.memory_size, 8192)
        for footprint in (4095, 0, 0x01FF0000 - 0x00100000 + 1):
            with self.assertRaises(ValueError):
                build_metadata_with_memory(4096, 0, footprint)

    def test_parser_rejects_memory_footprint_smaller_than_payload(self):
        blob = bytearray(build_metadata(4096))
        fields = list(HEADER_STRUCT.unpack(blob))
        values = list(fields[1:-1])
        values[8] = 1  # memory_size, after the capacity field
        checksum = (-sum(values)) & 0xFFFFFFFF
        forged = HEADER_STRUCT.pack(fields[0], *values, checksum)
        with self.assertRaises(ValueError):
            parse_metadata(forged)

    def test_protected_region_intersections_use_half_open_ranges(self):
        self.assertFalse(ranges_intersect((0x100000, 0x110000), (0x110000, 0x120000)))
        self.assertTrue(ranges_intersect((0x100000, 0x120000), (0x11F000, 0x121000)))
        with self.assertRaises(ValueError):
            ranges_intersect((0x120000, 0x100000), (0x100000, 0x110000))

    def test_only_a_single_usable_e820_region_may_cover_kernel(self):
        load = (0x100000, 0x300000)
        self.assertTrue(range_is_usable(load, [(0x100000, 0x400000, 1)]))
        self.assertFalse(range_is_usable(load, [(0x100000, 0x100000, 1), (0x200000, 0x100000, 1)]))
        self.assertFalse(range_is_usable(load, [(0x100000, 0x400000, 1), (0x180000, 0x1000, 2)]))

    def test_entrypoint_must_be_inside_loaded_executable_range(self):
        bounds = (0x100000, 0x200000)
        self.assertTrue(validate_entrypoint(bounds, 0x100000, ((0x100000, 0x110000),)))
        self.assertFalse(validate_entrypoint(bounds, 0x200000, ((0x100000, 0x110000),)))
        self.assertFalse(validate_entrypoint(bounds, 0x120000, ((0x100000, 0x110000),)))

    def test_metadata_parser_rejects_short_header_and_wrong_magic(self):
        with self.assertRaises(ValueError):
            parse_metadata(b"short")
        blob = bytearray(build_metadata(4096))
        blob[:4] = b"BAD!"
        with self.assertRaises(ValueError):
            parse_metadata(blob)

    def test_packaged_image_detects_truncation_and_payload_corruption(self):
        boot = bytearray(512)
        boot[510:512] = b"\x55\xaa"
        image = package_image(bytes(boot), b"stage2", b"known kernel payload")
        meta = validate_disk_image(image)
        self.assertEqual(meta.kernel_size, len(b"known kernel payload"))
        with self.assertRaises(ValueError):
            validate_disk_image(image[:-512])
        damaged = bytearray(image)
        damaged[meta.kernel_lba * 512] ^= 0x80
        with self.assertRaises(ValueError):
            validate_disk_image(damaged)

    def test_packer_rejects_stage1_or_stage2_overflow(self):
        boot = bytearray(512)
        boot[510:512] = b"\x55\xaa"
        with self.assertRaises(ValueError):
            package_image(bytes(boot), bytes(STAGE2_SECTORS * 512 + 1), b"kernel")
        with self.assertRaises(ValueError):
            package_image(bytes(512), b"stage2", b"kernel")

    def test_unaligned_payload_checksums_cover_partial_final_word(self):
        boot = bytearray(512)
        boot[510:512] = b"\x55\xaa"
        for payload in (b"x", b"xy", b"xyz", b"xyzw", b"xyz12"):
            image = package_image(bytes(boot), b"stage2", payload)
            self.assertEqual(validate_disk_image(image).content_checksum,
                             content_checksum(payload))

    def test_capacity_boundary_and_identity_map_coverage(self):
        self.assertEqual(image_sector_count(MAX_KERNEL_BYTES), 32768)
        self.assertTrue(page_table_covers((0x100000, 0x1100000)))
        self.assertFalse(page_table_covers((0x100000, 0x40000000 + 1)))

    def test_e820_rejects_wrapping_and_reserved_overlap(self):
        load = (0x100000, 0x200000)
        self.assertFalse(range_is_usable(load, [(0x100000, 0x1_0000_0000, 1)]))
        self.assertFalse(range_is_usable(load, [(0, 0x300000, 1), (0x180000, 0x1000, 2)]))

    def test_valid_checksum_cannot_authorize_noncontract_destination(self):
        blob = bytearray(build_metadata(4096))
        fields = list(HEADER_STRUCT.unpack(blob))
        # Rebuild a self-consistent checksum after changing both destination and entry.
        values = list(fields[1:-1])
        values[5] = 0xA0000
        values[6] = 0xA0000
        header_checksum = (-sum(values)) & 0xFFFFFFFF
        forged = HEADER_STRUCT.pack(fields[0], *values, header_checksum)
        with self.assertRaises(ValueError):
            parse_metadata(forged)


if __name__ == "__main__":
    unittest.main()

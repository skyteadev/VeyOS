"""Shared BIOS image contract and deterministic raw-image packager."""

from dataclasses import dataclass
from pathlib import Path
import subprocess
import struct


SECTOR_SIZE = 512
STAGE2_SECTORS = 32
STAGE2_BYTES = STAGE2_SECTORS * SECTOR_SIZE
STAGE2_LBA = 1
STAGE2_LOAD = 0x8000
STAGE2_ENTRY = 0x8000
STAGE2_HEADER_OFFSET = 0x100
KERNEL_LBA = STAGE2_LBA + STAGE2_SECTORS
KERNEL_LOAD_BASE = 0x0010_0000
MAX_KERNEL_BYTES = 16 * 1024 * 1024
IDENTITY_MAP_BYTES = 1024 * 1024 * 1024
BOOT_STACK_TOP = 0x0200_0000
BOOT_STACK_BYTES = 64 * 1024
BOOT_STACK_BASE = BOOT_STACK_TOP - BOOT_STACK_BYTES
HEADER_MAGIC = b"VYB1"
HEADER_VERSION = 2
HEADER_STRUCT = struct.Struct("<4s11I")
HEADER_SIZE = HEADER_STRUCT.size


@dataclass(frozen=True)
class KernelMetadata:
    kernel_size: int
    kernel_lba: int
    kernel_sectors: int
    load_base: int
    entrypoint: int
    capacity: int
    memory_size: int
    content_checksum: int


def image_sector_count(byte_size: int) -> int:
    if not isinstance(byte_size, int) or byte_size <= 0 or byte_size > MAX_KERNEL_BYTES:
        raise ValueError("kernel size is outside the supported nonzero capacity")
    sectors = (byte_size + SECTOR_SIZE - 1) // SECTOR_SIZE
    if sectors > 0xFFFF:
        raise ValueError("sector count does not fit the loader contract")
    return sectors


def load_end(start: int, byte_size: int) -> int:
    if start < 0 or byte_size <= 0 or byte_size > MAX_KERNEL_BYTES:
        raise ValueError("invalid kernel load range")
    end = start + byte_size
    if start > 0xFFFF_FFFF or end > 0xFFFF_FFFF:
        raise ValueError("32-bit protected-mode address overflow")
    return end


def ranges_intersect(first: tuple[int, int], second: tuple[int, int]) -> bool:
    a0, a1 = first
    b0, b1 = second
    if a0 < 0 or b0 < 0 or a1 < a0 or b1 < b0:
        raise ValueError("ranges must be valid half-open intervals")
    return a0 < b1 and b0 < a1


def range_is_usable(load_range: tuple[int, int], e820: list[tuple[int, int, int]]) -> bool:
    start, end = load_range
    if start < 0 or end <= start or end > 0xFFFF_FFFF:
        return False
    covered = False
    for base, length, kind in e820:
        if base < 0 or length < 0 or base + length > 0x1_0000_0000:
            return False
        region = (base, base + length)
        if kind != 1 and ranges_intersect(load_range, region):
            return False
        if kind == 1 and base <= start and end <= base + length:
            covered = True
    return covered


def validate_entrypoint(
    load_range: tuple[int, int], entrypoint: int, executable_ranges: tuple[tuple[int, int], ...]
) -> bool:
    start, end = load_range
    if not (start <= entrypoint < end):
        return False
    return any(a <= entrypoint < b and start <= a < b <= end for a, b in executable_ranges)


def page_table_covers(load_range: tuple[int, int], mapped_bytes: int = IDENTITY_MAP_BYTES) -> bool:
    start, end = load_range
    return 0 <= start < end <= mapped_bytes


def _checksum(fields: tuple[int, ...]) -> int:
    return (-sum(fields)) & 0xFFFF_FFFF


def content_checksum(data: bytes) -> int:
    total = 0
    for offset in range(0, len(data), 4):
        total = (total + int.from_bytes(data[offset : offset + 4].ljust(4, b"\0"), "little")) & 0xFFFF_FFFF
    return total


def build_metadata(kernel_size: int, checksum: int = 0) -> bytes:
    return build_metadata_with_memory(kernel_size, checksum, kernel_size)


def build_metadata_with_memory(kernel_size: int, checksum: int, memory_size: int) -> bytes:
    sectors = image_sector_count(kernel_size)
    memory_end = KERNEL_LOAD_BASE + memory_size
    if (memory_size < kernel_size or memory_size <= 0 or
            memory_end > BOOT_STACK_BASE or memory_end > IDENTITY_MAP_BYTES or
            memory_end > 0xFFFF_FFFF):
        raise ValueError("kernel memory footprint exceeds the safe BIOS range")
    fields = (
        HEADER_VERSION,
        HEADER_SIZE,
        kernel_size,
        KERNEL_LBA,
        sectors,
        KERNEL_LOAD_BASE,
        KERNEL_LOAD_BASE,
        MAX_KERNEL_BYTES,
        memory_size,
        checksum & 0xFFFF_FFFF,
    )
    return HEADER_STRUCT.pack(HEADER_MAGIC, *fields, _checksum(fields))


def parse_metadata(blob: bytes | bytearray | memoryview) -> KernelMetadata:
    if len(blob) < HEADER_SIZE:
        raise ValueError("truncated BIOS kernel metadata")
    (magic, version, header_size, size, lba, sectors, base, entry, capacity,
     memory_size, image_sum, checksum) = (
        HEADER_STRUCT.unpack_from(blob)
    )
    fields = (version, header_size, size, lba, sectors, base, entry, capacity, memory_size, image_sum)
    if magic != HEADER_MAGIC or version != HEADER_VERSION or header_size != HEADER_SIZE:
        raise ValueError("unsupported BIOS kernel metadata")
    if (sum(fields) + checksum) & 0xFFFF_FFFF:
        raise ValueError("BIOS kernel metadata checksum mismatch")
    if capacity != MAX_KERNEL_BYTES or lba != KERNEL_LBA or base != KERNEL_LOAD_BASE or entry != base:
        raise ValueError("BIOS kernel metadata violates the compiled loader contract")
    if sectors != image_sector_count(size):
        raise ValueError("BIOS kernel sector count does not match image size")
    end = load_end(base, size)
    if not page_table_covers((base, end)):
        raise ValueError("kernel load range exceeds bootstrap page-table coverage")
    memory_end = base + memory_size
    if (memory_size < size or memory_end > BOOT_STACK_BASE or
            memory_end > IDENTITY_MAP_BYTES or memory_end > 0xFFFF_FFFF):
        raise ValueError("kernel/BSS footprint exceeds safe BIOS memory bounds")
    return KernelMetadata(size, lba, sectors, base, entry, capacity, memory_size, image_sum)


def validate_disk_image(image: bytes) -> KernelMetadata:
    metadata_start = SECTOR_SIZE + STAGE2_HEADER_OFFSET
    metadata = parse_metadata(image[metadata_start : metadata_start + HEADER_SIZE])
    expected_sectors = metadata.kernel_lba + metadata.kernel_sectors
    expected_bytes = expected_sectors * SECTOR_SIZE
    if len(image) < expected_bytes:
        raise ValueError("truncated BIOS disk image")
    kernel_start = metadata.kernel_lba * SECTOR_SIZE
    kernel = image[kernel_start : kernel_start + metadata.kernel_size]
    if len(kernel) != metadata.kernel_size or content_checksum(kernel) != metadata.content_checksum:
        raise ValueError("BIOS kernel payload checksum mismatch")
    return metadata


def package_image(
    boot_sector: bytes, stage2: bytes, kernel: bytes, memory_size: int | None = None
) -> bytes:
    if len(boot_sector) != SECTOR_SIZE or boot_sector[510:512] != b"\x55\xaa":
        raise ValueError("BIOS stage 1 must be a signed 512-byte boot sector")
    if len(stage2) > STAGE2_BYTES:
        raise ValueError("BIOS stage 2 exceeds its fixed low-memory slot")
    if not kernel:
        raise ValueError("kernel image is empty")
    metadata = build_metadata_with_memory(
        len(kernel), content_checksum(kernel), len(kernel) if memory_size is None else memory_size
    )
    stage2_slot = bytearray(STAGE2_BYTES)
    stage2_slot[: len(stage2)] = stage2
    stage2_slot[STAGE2_HEADER_OFFSET : STAGE2_HEADER_OFFSET + HEADER_SIZE] = metadata
    parse_metadata(stage2_slot[STAGE2_HEADER_OFFSET :])
    padded_kernel = kernel + bytes((-len(kernel)) % SECTOR_SIZE)
    return boot_sector + bytes(stage2_slot) + padded_kernel


def elf_required_memory_size(elf_path: Path) -> int:
    """Read linked __kernel_end using llvm-nm; end includes zeroed BSS."""
    result = subprocess.run(
        ["llvm-nm", "-n", str(elf_path)], check=True, capture_output=True, text=True
    )
    for line in result.stdout.splitlines():
        fields = line.split()
        if fields and fields[-1] == "__kernel_end":
            end = int(fields[0], 16)
            size = end - KERNEL_LOAD_BASE
            if size <= 0:
                raise ValueError("linked __kernel_end precedes BIOS load base")
            return size
    raise ValueError("kernel ELF does not export __kernel_end")


def package_files(
    boot_path: Path, stage2_path: Path, kernel_path: Path, output_path: Path,
    memory_size: int | None = None,
) -> KernelMetadata:
    boot = boot_path.read_bytes()
    stage2 = stage2_path.read_bytes()
    kernel = kernel_path.read_bytes()
    image = package_image(boot, stage2, kernel, memory_size)
    metadata_start = SECTOR_SIZE + STAGE2_HEADER_OFFSET
    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_bytes(image)
    metadata = validate_disk_image(image)
    if metadata_start != SECTOR_SIZE + STAGE2_HEADER_OFFSET:
        raise AssertionError("metadata layout drift")
    return metadata

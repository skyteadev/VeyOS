#!/usr/bin/env python3
"""Create or validate a VeyOS BIOS disk using the versioned stage-2 contract."""

import argparse
import json
from pathlib import Path
import sys

from bios_loader import (
    HEADER_SIZE,
    KERNEL_LBA,
    KERNEL_LOAD_BASE,
    MAX_KERNEL_BYTES,
    STAGE2_BYTES,
    build_metadata_with_memory,
    elf_required_memory_size,
    package_files,
)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--boot", type=Path)
    parser.add_argument("--stage2", type=Path)
    parser.add_argument("--kernel", type=Path, required=True)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--validate-kernel", action="store_true")
    parser.add_argument("--kernel-elf", type=Path,
                        help="linked kernel ELF used to include __kernel_end/BSS in E820 validation")
    parser.add_argument("--memory-size", type=int,
                        help="explicit total in-memory kernel footprint for raw-only packaging")
    args = parser.parse_args()

    size = args.kernel.stat().st_size
    if size <= 0 or size > MAX_KERNEL_BYTES:
        parser.error(f"flat kernel size {size} is outside 1..{MAX_KERNEL_BYTES} bytes")
    memory_size = (elf_required_memory_size(args.kernel_elf) if args.kernel_elf
                   else args.memory_size if args.memory_size is not None else size)
    if memory_size < size:
        parser.error(f"linked memory footprint {memory_size} is smaller than flat payload {size}")
    try:
        build_metadata_with_memory(size, 0, memory_size)
    except ValueError as error:
        parser.error(str(error))
    if args.validate_kernel:
        print(json.dumps({"kernel_bytes": size, "capacity_bytes": MAX_KERNEL_BYTES,
                          "headroom_bytes": MAX_KERNEL_BYTES - size,
                          "kernel_memory_bytes": memory_size}, sort_keys=True))
        return 0
    if not (args.boot and args.stage2 and args.output):
        parser.error("--boot, --stage2 and --output are required unless --validate-kernel is used")
    if args.kernel_elf is None and args.memory_size is None:
        parser.error("raw-image packaging requires --kernel-elf or an explicit --memory-size")

    metadata = package_files(args.boot, args.stage2, args.kernel, args.output, memory_size)
    print(json.dumps({
        "output": str(args.output),
        "kernel_bytes": metadata.kernel_size,
        "kernel_sectors": metadata.kernel_sectors,
        "kernel_lba": metadata.kernel_lba,
        "kernel_load_base": hex(metadata.load_base),
        "kernel_entry": hex(metadata.entrypoint),
        "capacity_bytes": metadata.capacity,
        "kernel_memory_bytes": metadata.memory_size,
        "stage2_slot_bytes": STAGE2_BYTES,
        "metadata_bytes": HEADER_SIZE,
        "image_bytes": args.output.stat().st_size,
    }, sort_keys=True))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError) as error:
        print(f"BIOS image packaging failed: {error}", file=sys.stderr)
        raise SystemExit(1)

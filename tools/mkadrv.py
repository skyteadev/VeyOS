#!/usr/bin/env python3
import argparse
import struct
from pathlib import Path


ADRV_MAGIC = b"ADRV"
ADRV_VERSION = 1
ADRV_ARCH_X86_64 = 0x8664
ADRV_HEADER_LEN = 36

DRIVER_TYPES = {
    "unknown": 0,
    "usb": 1,
    "network": 2,
    "storage": 3,
    "display": 4,
    "fs": 5,
}


def main() -> None:
    parser = argparse.ArgumentParser(description="Build a VeyOS .adrv container")
    parser.add_argument("--type", default="usb", choices=DRIVER_TYPES.keys())
    parser.add_argument("--entry", default="demo_init")
    parser.add_argument("--flags", default="0x1")
    parser.add_argument("--payload", default="abi=1\ninit=demo_init\nmessage=VeyOS dynamic driver demo\n")
    parser.add_argument("output")
    args = parser.parse_args()

    entry = args.entry.encode("ascii")
    payload = args.payload.encode("ascii")
    flags = int(args.flags, 0)

    entry_offset = ADRV_HEADER_LEN
    payload_offset = entry_offset + len(entry)
    header = bytearray(ADRV_HEADER_LEN)
    header[0:4] = ADRV_MAGIC
    struct.pack_into(
        "<HHHHIIIIHI",
        header,
        4,
        ADRV_VERSION,
        ADRV_HEADER_LEN,
        ADRV_ARCH_X86_64,
        DRIVER_TYPES[args.type],
        flags,
        payload_offset,
        len(payload),
        entry_offset,
        len(entry),
        0,
    )

    out = Path(args.output)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(bytes(header) + entry + payload)


if __name__ == "__main__":
    main()

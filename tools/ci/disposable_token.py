#!/usr/bin/env python3
"""Create the QEMU-only diagnostic capability file without overwriting data."""
from __future__ import annotations

import argparse
from pathlib import Path

TOKEN = b"VEYOS-M16-DISPOSABLE-DISK-ONLY\n"


def ensure(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        with path.open("xb") as stream:
            stream.write(TOKEN)
    except FileExistsError:
        if not path.is_file() or path.read_bytes() != TOKEN:
            raise SystemExit(f"refusing unexpected disposable-token file: {path}")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("path", type=Path)
    args = parser.parse_args()
    ensure(args.path)
    print(f"QEMU disposable-disk token ready: {args.path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

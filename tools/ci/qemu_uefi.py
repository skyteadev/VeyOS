"""Construct correct QEMU UEFI arguments for combined or split OVMF installs."""
from __future__ import annotations

import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def firmware_args(label: str) -> list[str]:
    """Return QEMU args; split OVMF installs use separate pflash devices.

    A writable copy of the VARS template is created for each QEMU process so
    concurrent tests and package-owned firmware files cannot share mutations.
    """
    code_name = os.environ.get("OVMF_CODE")
    vars_name = os.environ.get("OVMF_VARS")
    if code_name and vars_name:
        code = Path(code_name).resolve(strict=True)
        template = Path(vars_name).resolve(strict=True)
        safe_label = "".join(ch if ch.isalnum() or ch in "-_." else "_" for ch in label)
        fd, writable_vars = tempfile.mkstemp(prefix=f"veyos-{safe_label}-vars-", suffix=".fd")
        os.close(fd)
        shutil.copyfile(template, writable_vars)
        return [
            "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,unit=1,file={writable_vars}",
        ]

    combined = os.environ.get("OVMF", "/usr/share/edk2/x64/OVMF.4m.fd")
    if not Path(combined).is_file():
        raise FileNotFoundError(f"no usable OVMF firmware configured: {combined}")
    return ["-bios", str(Path(combined).resolve())]


def main(argv: list[str] | None = None) -> int:
    """Insert the configured firmware arguments into a QEMU command."""
    args = sys.argv[1:] if argv is None else argv
    if len(args) < 3 or args[0] != "--label" or "--" not in args:
        print("usage: qemu_uefi.py --label LABEL -- QEMU [QEMU-ARG ...]", file=sys.stderr)
        return 2
    separator = args.index("--")
    if separator < 2 or separator == len(args) - 1:
        print("qemu_uefi.py: expected a QEMU command after --", file=sys.stderr)
        return 2
    label = args[1]
    command = args[separator + 1:]
    try:
        return subprocess.call(command[:1] + firmware_args(label) + command[1:])
    except (OSError, ValueError) as error:
        print(f"qemu_uefi.py: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())

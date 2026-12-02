#!/usr/bin/env python3
"""Find a usable QEMU UEFI image without replacing package-owned files."""
from __future__ import annotations

import os
from pathlib import Path
import json
import sys

MIB4 = 4 * 1024 * 1024


def usable(path: Path) -> bool:
    try:
        return path.is_file() and os.access(path, os.R_OK) and path.stat().st_size == MIB4
    except OSError:
        return False


def main() -> int:
    direct = [
        Path(os.environ["OVMF"]) if os.environ.get("OVMF") else None,
        Path("/usr/share/edk2/x64/OVMF.4m.fd"),
        Path("/usr/share/OVMF/OVMF.fd"),
        Path("/usr/share/OVMF/OVMF_4M.fd"),
    ]
    for path in direct:
        if path is not None and usable(path):
            print(path.resolve())
            return 0

    pairs = [
        ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
        ("/usr/share/edk2/x64/OVMF_CODE_4M.fd", "/usr/share/edk2/x64/OVMF_VARS_4M.fd"),
        ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
        ("/usr/share/OVMF/OVMF_CODE.fd", "/usr/share/OVMF/OVMF_VARS.fd"),
    ]
    # Prefer QEMU's installed firmware descriptors over distro-specific names.
    for descriptor in sorted(Path("/usr/share/qemu/firmware").glob("*ovmf*x86_64*.json")):
        try:
            mapping = json.loads(descriptor.read_text()).get("mapping", {})
            code = mapping.get("executable", {}).get("filename")
            variables = mapping.get("nvram-template", mapping.get("nvram_template", {})).get("filename")
            if code and variables:
                pairs.insert(0, (code, variables))
        except (OSError, json.JSONDecodeError, AttributeError):
            continue
    for code_name, vars_name in pairs:
        code, variables = Path(code_name), Path(vars_name)
        try:
            if not code.is_file() or not variables.is_file():
                continue
            if code.stat().st_size + variables.stat().st_size != MIB4:
                continue
            destination_root = Path(os.environ.get("RUNNER_TEMP", "/tmp"))
            destination_root.mkdir(parents=True, exist_ok=True)
            destination = destination_root / "veyos-ovmf-4m.fd"
            temporary = destination.with_suffix(".fd.tmp")
            with temporary.open("wb") as output:
                for source in (code, variables):
                    with source.open("rb") as stream:
                        while chunk := stream.read(1024 * 1024):
                            output.write(chunk)
            if temporary.stat().st_size != MIB4:
                temporary.unlink(missing_ok=True)
                continue
            temporary.replace(destination)
            print(destination)
            return 0
        except OSError as error:
            print(f"could not assemble OVMF from {code} and {variables}: {error}", file=sys.stderr)

    print("No valid 4 MiB OVMF image or CODE/VARS pair was found", file=sys.stderr)
    for path in [Path(name) for pair in pairs for name in pair] + [p for p in direct if p]:
        try:
            print(f"  {path}: {path.stat().st_size} bytes", file=sys.stderr)
        except OSError:
            print(f"  {path}: unavailable", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())

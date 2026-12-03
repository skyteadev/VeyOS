#!/usr/bin/env python3
"""Find either a combined OVMF image or a matching CODE/VARS pair."""
from __future__ import annotations

import json
import os
from pathlib import Path
import sys

MIB4 = 4 * 1024 * 1024


def usable(path: Path, size: int | None = None) -> bool:
    try:
        return path.is_file() and os.access(path, os.R_OK) and (size is None or path.stat().st_size == size)
    except OSError:
        return False


def resolve() -> dict[str, str] | None:
    direct = [
        Path(os.environ["OVMF"]) if os.environ.get("OVMF") else None,
        Path("/usr/share/edk2/x64/OVMF.4m.fd"),
        Path("/usr/share/OVMF/OVMF.fd"),
        Path("/usr/share/OVMF/OVMF_4M.fd"),
    ]
    for path in direct:
        if path is not None and usable(path, MIB4):
            return {"mode": "bios", "firmware": str(path.resolve())}

    pairs = [
        ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
        ("/usr/share/edk2/x64/OVMF_CODE_4M.fd", "/usr/share/edk2/x64/OVMF_VARS_4M.fd"),
        ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
        ("/usr/share/OVMF/OVMF_CODE.fd", "/usr/share/OVMF/OVMF_VARS.fd"),
    ]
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
        if usable(code) and usable(variables) and code.stat().st_size + variables.stat().st_size == MIB4:
            return {"mode": "pflash", "code": str(code.resolve()), "vars_template": str(variables.resolve())}
    return None


def main() -> int:
    result = resolve()
    if result is None:
        print("No usable 4 MiB OVMF image or matching CODE/VARS pair was found", file=sys.stderr)
        return 1
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

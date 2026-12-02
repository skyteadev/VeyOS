#!/usr/bin/env python3
"""Informational inventory of unsafe Rust blocks and declarations."""
from pathlib import Path
import json
import re

ROOT = Path(__file__).resolve().parents[2]
PATTERN = re.compile(r"\bunsafe\b")
roots = [ROOT / "kernel/src", ROOT / "uefi_loader/src", ROOT / "bootloader"]
findings = []
for base in roots:
    if not base.exists():
        continue
    for path in sorted(base.rglob("*")):
        if not path.is_file() or path.suffix not in {".rs", ".asm"}:
            continue
        for line_number, line in enumerate(path.read_text(errors="replace").splitlines(), 1):
            if PATTERN.search(line):
                findings.append({"path": str(path.relative_to(ROOT)), "line": line_number,
                                 "category": "unsafe keyword", "review_required": True})
out = ROOT / "ci-results/security/unsafe-inventory.json"
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(json.dumps({"status": "INFORMATIONAL", "count": len(findings),
                           "findings": findings,
                           "note": "Unsafe Rust/assembly is expected in this kernel; this inventory is not a vulnerability verdict."}, indent=2) + "\n")
print(f"unsafe sites inventoried: {len(findings)} (informational; no automatic severity claim)")

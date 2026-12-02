#!/usr/bin/env python3
"""Run a fresh M18 crash/replay case on private M19.2-A.1 disposable media."""
from pathlib import Path
import os
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "milestone19.2-a1-artifacts" / "m18-crash"
OUT.mkdir(parents=True, exist_ok=True)
token = OUT / "disposable-token"
expected = b"VEYOS-M16-DISPOSABLE-DISK-ONLY\n"
if token.exists():
    if token.read_bytes() != expected:
        raise SystemExit(f"refusing unexpected token contents: {token}")
else:
    token.write_bytes(expected)
for name in ("veyos-bios.img", "veyos-uefi.iso"):
    if not (OUT / "media" / name).is_file():
        raise SystemExit(f"M18 private diagnostic media is missing: {name}")
env = os.environ.copy()
env["M18_RUN_ID"] = "m19a1-" + time.strftime("%Y%m%d-%H%M%S", time.gmtime())
subprocess.run(["python3", str(OUT / "crash-replay-test.py")], cwd=ROOT,
               env=env, check=True, timeout=240)

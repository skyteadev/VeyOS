#!/usr/bin/env python3
"""Run the established M18 abrupt-replay scenario with private M19.1 media."""
from pathlib import Path
import os
import shutil
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "milestone19.1-artifacts" / "m18-crash"
OUT.mkdir(parents=True, exist_ok=True)
source_bios = ROOT / "build/veyos.img"
source_iso = ROOT / "milestone18-artifacts/iso/veyos.iso"
private_iso = OUT / "iso/veyos.iso"
private_iso.parent.mkdir(parents=True, exist_ok=True)
private_bios = OUT / "veyos-bios.img"
for source, destination in ((source_bios, private_bios), (source_iso, private_iso)):
    if not source.is_file():
        raise SystemExit(f"existing verified M18 diagnostic media unavailable: {source}")
    if destination.exists():
        raise SystemExit(f"refusing to overwrite private M19.1 media: {destination}")
    shutil.copyfile(source, destination)
token = OUT / "disposable-token"
token.write_bytes(b"VEYOS-M16-DISPOSABLE-DISK-ONLY\n")
source = (ROOT / "milestone18-artifacts/crash-replay-test.py").read_text()
source = source.replace(
    'OUT = ROOT / "milestone18-artifacts"',
    'OUT = ROOT / "milestone19.1-artifacts" / "m18-crash"',
)
source = source.replace(
    'BIOS = ROOT / "build/veyos.img"',
    'BIOS = OUT / "veyos-bios.img"',
)
private_script = OUT / "crash-replay-test.py"
private_script.write_text(source)
env = os.environ.copy()
env["M18_RUN_ID"] = f"m191-{time.strftime('%Y%m%d-%H%M%S', time.gmtime())}"
subprocess.run(["python3", str(private_script)], cwd=ROOT, env=env, check=True, timeout=240)

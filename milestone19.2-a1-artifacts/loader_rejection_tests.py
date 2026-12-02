#!/usr/bin/env python3
"""Exercise boot-time rejection paths using only fresh disposable image copies."""
from pathlib import Path
import json
import struct
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
ART = ROOT / "milestone19.2-a1-artifacts"
MEDIA = ART / "media"
OUT = ART / "serial"
SECTOR = 512
META = SECTOR + 0x100
HEADER = struct.Struct("<4s11I")
KERNEL_LBA = 33

def run_case(name, image, expected):
    path = OUT / f"reject-{name}.img"
    serial = OUT / f"reject-{name}.log"
    debug = OUT / f"reject-{name}-debug.log"
    path.write_bytes(image)
    serial.write_bytes(b"")
    command = ["qemu-system-x86_64", "-machine", "pc", "-accel", "tcg,thread=multi",
               "-smp", "cpus=1", "-m", "128M", "-no-reboot", "-no-shutdown",
               "-display", "none", "-serial", f"file:{serial}", "-monitor", "none",
               "-debugcon", f"file:{debug}", "-global", "isa-debugcon.iobase=0xe9",
               "-drive", f"format=raw,file={path},snapshot=on"]
    proc = subprocess.Popen(command, cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    start = time.monotonic()
    try:
        deadline = start + 8
        found = False
        while time.monotonic() < deadline:
            text = debug.read_text(errors="replace") if debug.exists() else ""
            if expected in text:
                found = True
                break
            if "[SHELL] prompt ready" in text:
                break
            if proc.poll() is not None:
                break
            time.sleep(.05)
        text = debug.read_text(errors="replace") if debug.exists() else ""
        kernel_text = serial.read_text(errors="replace") if serial.exists() else ""
        return {"case": name, "expected_diagnostic": expected,
                "observed": expected in text, "unexpected_shell": "[SHELL] prompt ready" in kernel_text,
                "elapsed_seconds": round(time.monotonic() - start, 3),
                "command": command, "serial_log": str(serial.relative_to(ROOT)),
                "debug_log": str(debug.relative_to(ROOT)),
                "status": "PASS" if found and "[SHELL] prompt ready" not in kernel_text else "FAIL"}
    finally:
        if proc.poll() is None:
            proc.terminate()
            try: proc.wait(timeout=2)
            except subprocess.TimeoutExpired: proc.kill(); proc.wait(timeout=2)

def main():
    OUT.mkdir(parents=True, exist_ok=True)
    source = (MEDIA / "veyos-bios.img").read_bytes()
    rows = []
    # Valid stage2 metadata but disk shorter than declared kernel extent.
    rows.append(run_case("truncated", source[:(KERNEL_LBA + 1) * SECTOR],
                         "[BIOS:ERR] disk extent missing or truncated"))
    # Version tamper is caught by metadata validation before any kernel read.
    bad_version = bytearray(source)
    struct.pack_into("<I", bad_version, META + 4, 0xFFFFFFFF)
    rows.append(run_case("malformed-version", bytes(bad_version),
                         "[BIOS:ERR] invalid kernel metadata/size"))
    # Self-consistent metadata cannot move the fixed load destination/entrypoint.
    bad_destination = bytearray(source)
    fields = list(HEADER.unpack_from(bad_destination, META))
    values = fields[1:-1]
    values[5] = 0xA0000
    values[6] = 0xA0000
    header_checksum = (-sum(values)) & 0xFFFFFFFF
    HEADER.pack_into(bad_destination, META, fields[0], *values, header_checksum)
    rows.append(run_case("invalid-destination", bytes(bad_destination),
                         "[BIOS:ERR] invalid kernel metadata/size"))
    # The flat payload can be small while linked BSS extends into the reserved stack.
    bad_footprint = bytearray(source)
    fields = list(HEADER.unpack_from(bad_footprint, META))
    values = fields[1:-1]
    values[8] = 0x01FF0000 - 0x00100000 + 1
    header_checksum = (-sum(values)) & 0xFFFFFFFF
    HEADER.pack_into(bad_footprint, META, fields[0], *values, header_checksum)
    rows.append(run_case("stack-overlapping-footprint", bytes(bad_footprint),
                         "[BIOS:ERR] kernel range invalid/overlapping"))
    result = {"cases": rows, "summary": {"pass": sum(r["status"] == "PASS" for r in rows),
              "fail": sum(r["status"] == "FAIL" for r in rows), "skip": 0}}
    (ART / "loader-rejection.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result["summary"], sort_keys=True))
    if result["summary"]["fail"]: raise SystemExit(1)
if __name__ == "__main__": main()

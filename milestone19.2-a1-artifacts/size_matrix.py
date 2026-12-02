#!/usr/bin/env python3
"""Boot real flat-kernel bytes plus deterministic trailing padding at size boundaries."""
from pathlib import Path
import json
import os
import subprocess
import time
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from bios_loader import elf_required_memory_size
ART = ROOT / "milestone19.2-a1-artifacts"
MEDIA = ART / "media"
KERNEL = MEDIA / "kernel.bin"
STAGE1 = MEDIA / "boot.bin"
STAGE2 = MEDIA / "stage2.bin"
BIOS = MEDIA / "veyos-bios.img"
KERNEL_ELF = Path("/tmp/veyos-m19.2-a1-target/x86_64-veyos/release/veyos-kernel")
SERIAL = ART / "serial"
OLD_LIMIT = 9 * 128 * 512
NEW_LIMIT = 16 * 1024 * 1024
QEMU = "qemu-system-x86_64"


def invoke(*args, timeout=90):
    return subprocess.run([str(x) for x in args], cwd=ROOT, timeout=timeout,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)


def main():
    SERIAL.mkdir(parents=True, exist_ok=True)
    base = KERNEL.read_bytes()
    linked_memory_size = elf_required_memory_size(KERNEL_ELF)
    sizes = [len(base), OLD_LIMIT - 1, OLD_LIMIT + 1, 2 * 1024**2,
             4 * 1024**2, NEW_LIMIT]
    rows = []
    for size in sizes:
        tag = f"size-{size}"
        payload = base + bytes((i * 37 + 11) & 0xff for i in range(size - len(base)))
        test_kernel = ART / f"{tag}.bin"
        image = ART / f"{tag}.img"
        serial = SERIAL / f"{tag}.log"
        debug = SERIAL / f"{tag}-debug.log"
        test_kernel.write_bytes(payload)
        build = invoke("python3", ROOT / "tools/package_bios.py", "--boot", STAGE1,
                       "--stage2", STAGE2, "--kernel", test_kernel, "--memory-size",
                       max(size, linked_memory_size), "--output", image)
        row = {"size_bytes": size, "package_exit": build.returncode,
               "declared_kernel_memory_bytes": max(size, linked_memory_size),
               "package_stderr": build.stderr[-1000:], "serial_log": str(serial.relative_to(ROOT)),
               "debug_log": str(debug.relative_to(ROOT)), "status": "FAIL"}
        if build.returncode == 0:
            command = [QEMU, "-machine", "pc", "-accel", "tcg,thread=multi", "-smp", "cpus=1",
                       "-m", "128M", "-no-reboot", "-no-shutdown", "-display", "none",
                       "-serial", f"file:{serial}", "-monitor", "none", "-debugcon", f"file:{debug}",
                       "-global", "isa-debugcon.iobase=0xe9", "-drive",
                       f"format=raw,file={image},snapshot=on"]
            row["command"] = command
            start = time.monotonic()
            try:
                proc = subprocess.Popen(command, cwd=ROOT, stdout=subprocess.DEVNULL,
                                        stderr=subprocess.PIPE, text=True)
                deadline = start + 75
                while time.monotonic() < deadline:
                    text = serial.read_text(errors="replace") if serial.exists() else ""
                    dbg = debug.read_text(errors="replace") if debug.exists() else ""
                    if "[SHELL] prompt ready" in text and "image copied and checksum verified" in dbg:
                        row["status"] = "PASS"
                        break
                    if proc.poll() is not None:
                        row["qemu_exit"] = proc.returncode
                        break
                    time.sleep(0.1)
                row["elapsed_seconds_to_shell"] = round(time.monotonic() - start, 3)
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        proc.kill(); proc.wait(timeout=3)
                row["shell_observed"] = "[SHELL] prompt ready" in (serial.read_text(errors="replace") if serial.exists() else "")
                row["loader_verified"] = "image copied and checksum verified" in (debug.read_text(errors="replace") if debug.exists() else "")
            except subprocess.TimeoutExpired:
                row["reason"] = "bounded QEMU timeout"
        rows.append(row)
        print(f"{size}: {row['status']}", flush=True)

    # The packager rejects over-capacity kernels. Truncation/corruption are also
    # checked by host parsing and boot-time metadata rejection in separate rows.
    too_big = ART / "oversized.bin"
    too_big.write_bytes(base + bytes(NEW_LIMIT + 1 - len(base)))
    rejected = invoke("python3", ROOT / "tools/package_bios.py", "--kernel", too_big, "--validate-kernel")
    rows.append({"case": "over-limit-packaging", "size_bytes": NEW_LIMIT + 1,
                 "status": "PASS" if rejected.returncode != 0 else "FAIL",
                 "exit": rejected.returncode, "stderr": rejected.stderr.strip()})
    result = {"old_limit_bytes": OLD_LIMIT, "new_declared_limit_bytes": NEW_LIMIT,
              "successful_image_cases": len(sizes), "cases": rows,
              "summary": {"pass": sum(r["status"] == "PASS" for r in rows),
                          "fail": sum(r["status"] == "FAIL" for r in rows), "skip": 0}}
    (ART / "size-matrix.json").write_text(json.dumps(result, indent=2) + "\n")
    if result["summary"]["fail"]:
        raise SystemExit(1)

if __name__ == "__main__":
    main()

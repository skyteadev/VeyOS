#!/usr/bin/env python3
"""Bidirectional BIOS/UEFI VDFS v2 persistence on fresh QEMU images only."""
import os as _os
import sys as _sys
_sys.path.insert(0, _os.path.join(_os.getcwd(), "tools", "ci"))
from qemu_uefi import firmware_args
import hashlib
import importlib.util
import json
import os
import pathlib
import socket
import subprocess
import time
import os

ROOT = pathlib.Path.cwd()
OUT = ROOT / "milestone18-artifacts"
TOKEN = OUT / "disposable-token"
FIXTURE = ROOT / "userland/compat_test/compat-test"
ISO = OUT / "iso/veyos.iso"
BIOS = ROOT / "build/veyos.img"
RUN_ID = os.environ.get("M18_RUN_ID", "")

import sys
sys.path.insert(0, str(ROOT / "tools/ci"))
from disposable_token import ensure as ensure_disposable_token
ensure_disposable_token(TOKEN)


def run_path(stem, suffix):
    return f"{stem}-{RUN_ID}.{suffix}" if RUN_ID else f"{stem}.{suffix}"


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def qmp_quit(path):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(5)
        s.connect(str(path))
        f = s.makefile("rwb")
        f.readline()
        f.write(b'{"execute":"qmp_capabilities"}\n'); f.flush(); f.readline()
        f.write(b'{"execute":"quit"}\n'); f.flush(); f.readline()


def boot(name, firmware, disk, expected_marker):
    serial = OUT / run_path(f"{name}-serial", "log")
    qmp = OUT / run_path(name, "sock")
    qemu_log = OUT / run_path(f"{name}-qemu", "log")
    if qmp.exists():
        qmp.unlink()
    serial.write_bytes(b"")
    args = ["qemu-system-x86_64", "-accel", os.environ.get("VEYOS_QEMU_ACCEL", "tcg,thread=multi"), "-m", "128M", "-display", "none",
            "-serial", f"file:{serial}", "-qmp", f"unix:{qmp},server=on,wait=off",
            "-device", "ich9-ahci,id=ahci", "-drive", f"id=sata0,file={disk},if=none,format=raw",
            "-device", "ide-hd,drive=sata0,bus=ahci.0", "-fw_cfg",
            f"name=opt/veyos/m16-disposable,file={TOKEN}", "-fw_cfg",
            f"name=opt/veyos/compat.elf,file={FIXTURE}", "-no-reboot", "-no-shutdown"]
    if firmware == "UEFI":
        args += firmware_args(name) + ["-boot", "order=d", "-cdrom", str(ISO)]
    else:
        args += ["-drive", f"format=raw,file={BIOS},index=0,media=disk,snapshot=on"]
    with qemu_log.open("w") as stderr:
        proc = subprocess.Popen(args, stderr=stderr)
        try:
            deadline = time.monotonic() + 90
            while time.monotonic() < deadline:
                log = serial.read_text(errors="replace")
                if "VDFS persistence probe FAILED" in log or "KERNEL PANIC" in log:
                    raise RuntimeError(f"{name}: failure marker; inspect {serial}")
                if expected_marker in log and "[TEST:M16] userspace fsync PASS" in log \
                        and "[TEST:M17] userspace fdatasync PASS" in log \
                        and "[SHELL] prompt ready" in log:
                    break
                if proc.poll() is not None:
                    raise RuntimeError(f"{name}: QEMU exited early")
                time.sleep(0.1)
            else:
                raise TimeoutError(f"{name}: serial marker timeout")
            qmp_quit(qmp)
            proc.wait(timeout=8)
            return {"name": name, "firmware": firmware, "status": "PASS",
                    "marker": expected_marker, "qemu_command": args,
                    "serial_log": serial.name, "image_sha256": sha(disk)}
        finally:
            if proc.poll() is None:
                proc.terminate(); proc.wait(timeout=5)


cases = [
    ("bios-seed-uefi-verify", "BIOS", run_path("m18-bios-seeded", "img"),
     "[M16] PERSIST_SEED_PASS files=3 bytes=78210", "[M16] PERSIST_REBOOT_VERIFY_PASS files=3 bytes=78210"),
    ("uefi-seed-bios-verify", "UEFI", run_path("m18-uefi-seeded", "img"),
     "[M16] PERSIST_SEED_PASS files=3 bytes=78210", "[M16] PERSIST_REBOOT_VERIFY_PASS files=3 bytes=78210"),
]
results = []
for stem, seed_firmware, image_name, seed_marker, verify_marker in cases:
    disk = OUT / image_name
    if disk.exists():
        raise SystemExit(f"refusing to overwrite existing diagnostic image: {disk}")
    subprocess.run(["qemu-img", "create", "-f", "raw", str(disk), "64M"], check=True)
    seed_name = stem + "-seed"
    verify_name = stem + "-reboot"
    results.append(boot(seed_name, seed_firmware, disk, seed_marker))
    other = "UEFI" if seed_firmware == "BIOS" else "BIOS"
    results.append(boot(verify_name, other, disk, verify_marker))

spec = importlib.util.spec_from_file_location("vdfs_check", ROOT / "tools/vdfs_check.py")
checker = importlib.util.module_from_spec(spec); spec.loader.exec_module(checker)
expected_files = {
    "/usrs/guest/m16/syscall-fsync.bin": b"userspace-fsync-persisted\n",
    "/usrs/guest/m16/syscall-fdatasync.bin": b"userspace-fdatasync-persisted\n",
}
for image_name in [case[2] for case in cases]:
    disk = OUT / image_name
    with disk.open("rb") as f:
        report = checker.check_image(f.read())
    if report["status"] != "clean" or report["version"] != 2:
        raise SystemExit(f"VDFS v2 checker rejected {disk.name}: {report['errors']}")
    by_path = {entry["path"]: entry for entry in report["files"]}
    for path, payload in expected_files.items():
        entry = by_path.get(path)
        if entry is None or entry["size"] != len(payload) \
                or entry["sha256"] != hashlib.sha256(payload).hexdigest():
            raise SystemExit(f"exact data mismatch: {disk.name}:{path}")
    report_path = OUT / f"{disk.stem}-fsck.json"
    with report_path.open("x") as f:
        json.dump(report, f, indent=2); f.write("\n")
(OUT / run_path("persistence-e2e", "json")).write_text(json.dumps(results, indent=2) + "\n")
print(json.dumps({"boots": results, "status": "PASS"}, indent=2))

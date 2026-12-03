#!/usr/bin/env python3
"""Two-boot BIOS seed / UEFI reboot VDFS persistence test on a new disposable image."""
import os as _os
import sys as _sys
_sys.path.insert(0, _os.path.join(_os.getcwd(), "tools", "ci"))
from qemu_uefi import firmware_args
import hashlib
import json
import pathlib
import os
import socket
import subprocess
import time

ROOT = pathlib.Path.cwd()
OUT = ROOT / "milestone17-artifacts"
DISK = OUT / os.environ.get("VEYOS_M17_DISK", "persist-e2e.img")
TOKEN = OUT / "disposable-token"
FIXTURE = ROOT / "userland/compat_test/compat-test"
ISO = OUT / "iso/veyos.iso"
BIOS_IMAGE = ROOT / "build/veyos.img"

import sys
sys.path.insert(0, str(ROOT / "tools/ci"))
from disposable_token import ensure as ensure_disposable_token
ensure_disposable_token(TOKEN)

if DISK.exists():
    raise SystemExit(f"refusing to overwrite existing diagnostic image: {DISK}")
subprocess.run(["qemu-img", "create", "-f", "raw", str(DISK), "64M"], check=True)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def qmp_quit(sock_path):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(5)
        s.connect(str(sock_path))
        f = s.makefile("rwb")
        f.readline()  # QMP greeting
        f.write(b'{"execute":"qmp_capabilities"}\n')
        f.flush()
        f.readline()
        f.write(b'{"execute":"quit"}\n')
        f.flush()
        f.readline()


def boot(name, uefi, expected_marker):
    log = OUT / f"{name}-serial.log"
    qmp = OUT / f"{name}.sock"
    stderr = OUT / f"{name}-qemu.log"
    if qmp.exists():
        qmp.unlink()
    args = ["qemu-system-x86_64", "-accel", os.environ.get("VEYOS_QEMU_ACCEL", "tcg,thread=multi"), "-m", "128M", "-display", "none",
            "-serial", f"file:{log}", "-qmp",
            f"unix:{qmp},server=on,wait=off", "-device", "ich9-ahci,id=ahci",
            "-drive", f"id=sata0,file={DISK},if=none,format=raw",
            "-device", "ide-hd,drive=sata0,bus=ahci.0", "-fw_cfg",
            f"name=opt/veyos/m16-disposable,file={TOKEN}", "-fw_cfg",
            f"name=opt/veyos/compat.elf,file={FIXTURE}", "-no-reboot", "-no-shutdown"]
    if uefi:
        args += firmware_args(name) + ["-boot", "order=d", "-cdrom", str(ISO)]
    else:
        args += ["-drive", f"format=raw,file={BIOS_IMAGE},index=0,media=disk,snapshot=on"]
    log.write_bytes(b"")
    with stderr.open("w") as err:
        proc = subprocess.Popen(args, stderr=err)
        try:
            deadline = time.monotonic() + 55
            while time.monotonic() < deadline:
                text = log.read_text(errors="replace")
                if "[M16] VDFS persistence probe FAILED" in text or "KERNEL PANIC" in text:
                    raise RuntimeError(f"{name}: diagnostic failure; inspect {log}")
                if expected_marker in text and "[TEST:M16] userspace fsync PASS" in text \
                        and "[TEST:M17] userspace fdatasync PASS" in text \
                        and "[SHELL] prompt ready" in text:
                    break
                if proc.poll() is not None:
                    raise RuntimeError(f"{name}: QEMU exited early; inspect {log}")
                time.sleep(0.1)
            else:
                raise TimeoutError(f"{name}: bounded boot marker timeout; inspect {log}")
            qmp_quit(qmp)
            proc.wait(timeout=8)
            return {"name": name, "status": "PASS", "marker": expected_marker,
                    "serial_log": log.name, "qemu_command": args,
                    "image_sha256": digest(DISK)}
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)


results = [
    boot("persist-e2e-bios-seed", False, "[M16] PERSIST_SEED_PASS files=3 bytes=78210"),
    boot("persist-e2e-uefi-reboot", True, "[M16] PERSIST_REBOOT_VERIFY_PASS files=3 bytes=78210"),
]
(OUT / "persistence-e2e.json").write_text(json.dumps(results, indent=2) + "\n")
# Inspect the same disposable disk without mounting or mutating it.
import importlib.util
spec = importlib.util.spec_from_file_location("vdfs_check", ROOT / "tools/vdfs_check.py")
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)
with DISK.open("rb") as disk_file:
    checked = checker.check_image(disk_file.read())
if checked["status"] != "clean":
    raise SystemExit(f"post-reboot checker rejected persistence image: {checked['errors']}")
expected = {
    "/usrs/guest/m16/syscall-fsync.bin": b"userspace-fsync-persisted\n",
    "/usrs/guest/m16/syscall-fdatasync.bin": b"userspace-fdatasync-persisted\n",
}
by_path = {entry["path"]: entry for entry in checked["files"]}
for path, payload in expected.items():
    import hashlib
    item = by_path.get(path)
    actual = hashlib.sha256(payload).hexdigest()
    if item is None or item["size"] != len(payload) or item["sha256"] != actual:
        raise SystemExit(f"exact-byte persistence mismatch: {path}")
(OUT / "fsck-valid.json").write_text(json.dumps(checked, indent=2) + "\n")
print(json.dumps({"boots": results, "checker_status": checked["status"],
                  "verified_files": {path: hashlib.sha256(data).hexdigest() for path, data in expected.items()}}, indent=2))

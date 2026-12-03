#!/usr/bin/env python3
"""Abrupt QEMU stop after durable journal commit; disposable image only."""
import os as _os
import sys as _sys
_sys.path.insert(0, _os.path.join(_os.getcwd(), "tools", "ci"))
from qemu_uefi import firmware_args
import hashlib
import importlib.util
import json
import pathlib
import socket
import subprocess
import time
import os

ROOT = pathlib.Path.cwd()
OUT = ROOT / "milestone18-artifacts"
RUN_ID = os.environ.get("M18_RUN_ID") or time.strftime("%Y%m%d-%H%M%S", time.gmtime())
IMAGE = OUT / f"m18-abrupt-replay-{RUN_ID}.img"
TOKEN = OUT / "disposable-token"
SERIAL = OUT / f"abrupt-crash-{RUN_ID}-serial.log"
QEMU_LOG = OUT / f"abrupt-crash-{RUN_ID}-qemu.log"
SOCK = OUT / f"abrupt-crash-{RUN_ID}.sock"
REPLAY_SERIAL = OUT / f"abrupt-replay-{RUN_ID}-serial.log"
ISO = OUT / "iso/veyos.iso"
BIOS = ROOT / "build/veyos.img"
FIXTURE = ROOT / "userland/compat_test/compat-test"
EXPECTED = b"M18 durable commit replay probe v1\n"

import sys
sys.path.insert(0, str(ROOT / "tools/ci"))
from disposable_token import ensure as ensure_disposable_token
ensure_disposable_token(TOKEN)

if IMAGE.exists():
    raise SystemExit(f"refusing to overwrite existing disposable image: {IMAGE}")
if not TOKEN.is_file() or not ISO.is_file() or not BIOS.is_file():
    raise SystemExit("build M18 diagnostics first (make m18-diagnostic-build)")
subprocess.run(["qemu-img", "create", "-f", "raw", str(IMAGE), "64M"], check=True)


def qmp_connect():
    end = time.monotonic() + 15
    while time.monotonic() < end:
        try:
            sock = socket.socket(socket.AF_UNIX)
            sock.settimeout(3)
            sock.connect(str(SOCK))
            file = sock.makefile("rwb")
            file.readline()
            def call(command, args=None):
                message = {"execute": command}
                if args is not None:
                    message["arguments"] = args
                file.write((json.dumps(message) + "\n").encode())
                file.flush()
                while True:
                    response = json.loads(file.readline())
                    if "return" in response or "error" in response:
                        return response
            call("qmp_capabilities")
            return sock, call
        except (FileNotFoundError, ConnectionError, OSError):
            time.sleep(0.1)
    raise TimeoutError("QMP socket did not become ready")


def qemu_args(firmware, serial, sock):
    args = ["qemu-system-x86_64", "-accel", os.environ.get("VEYOS_QEMU_ACCEL", "tcg,thread=multi"), "-m", "128M", "-display", "none",
            "-serial", f"file:{serial}", "-qmp", f"unix:{sock},server=on,wait=off",
            "-device", "ich9-ahci,id=ahci", "-drive",
            f"id=sata0,file={IMAGE},if=none,format=raw", "-device",
            "ide-hd,drive=sata0,bus=ahci.0", "-fw_cfg",
            f"name=opt/veyos/m16-disposable,file={TOKEN}", "-fw_cfg",
            f"name=opt/veyos/compat.elf,file={FIXTURE}", "-no-reboot", "-no-shutdown"]
    if firmware == "BIOS":
        return args + ["-drive", f"format=raw,file={BIOS},index=0,media=disk,snapshot=on"]
    return args + firmware_args(firmware) + ["-boot", "order=d", "-cdrom", str(ISO)]


SERIAL.write_bytes(b"")
if SOCK.exists():
    SOCK.unlink()
with QEMU_LOG.open("w") as qlog:
    proc = subprocess.Popen(qemu_args("BIOS", SERIAL, SOCK), stderr=qlog)
    try:
        sock, call = qmp_connect()
        deadline = time.monotonic() + 100
        while time.monotonic() < deadline:
            data = SERIAL.read_bytes()
            if b"[SHELL] prompt ready" in data:
                break
            if proc.poll() is not None:
                raise RuntimeError("BIOS QEMU exited before shell prompt")
            time.sleep(0.1)
        else:
            raise TimeoutError("BIOS shell prompt timeout")
        for char in "m18crash":
            key = {" ": "spc", "/": "slash", "-": "minus", ".": "dot"}.get(char, char)
            response = call("human-monitor-command", {"command-line": f"sendkey {key}"})
            if "error" in response:
                raise RuntimeError(f"QMP key injection failed: {response}")
            time.sleep(0.08)
        call("human-monitor-command", {"command-line": "sendkey ret"})
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            data = SERIAL.read_bytes()
            if b"[M18] CRASH_PROBE_FAILED" in data:
                raise RuntimeError("diagnostic crash operation failed; see serial log")
            if b"[M18] DURABLE_COMMIT_CRASH_POINT_REACHED" in data:
                break
            time.sleep(0.05)
        else:
            raise TimeoutError("durable commit crash marker timeout")
        sock.close()
    finally:
        # This is deliberately an abrupt stop: no QMP quit or guest shutdown.
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=8)

REPLAY_SERIAL.write_bytes(b"")
replay_sock = OUT / f"abrupt-replay-{RUN_ID}.sock"
if replay_sock.exists():
    replay_sock.unlink()
with (OUT / f"abrupt-replay-{RUN_ID}-qemu.log").open("w") as qlog:
    proc = subprocess.Popen(qemu_args("UEFI", REPLAY_SERIAL, replay_sock), stderr=qlog)
    try:
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            data = REPLAY_SERIAL.read_bytes()
            if b"[VDFS-JOURNAL] replay complete" in data and b"[SHELL] prompt ready" in data:
                break
            if b"KERNEL PANIC" in data or b"[VDFS-JOURNAL] recovery failed" in data:
                raise RuntimeError("journal replay/reboot failed; inspect serial log")
            if proc.poll() is not None:
                raise RuntimeError("UEFI QEMU exited before recovery prompt")
            time.sleep(0.1)
        else:
            raise TimeoutError("UEFI replay completion and shell prompt timeout")
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(5)
            sock.connect(str(replay_sock))
            stream = sock.makefile("rwb")
            stream.readline()
            stream.write(b'{"execute":"qmp_capabilities"}\n'); stream.flush(); stream.readline()
            stream.write(b'{"execute":"quit"}\n'); stream.flush(); stream.readline()
        proc.wait(timeout=8)
    finally:
        if proc.poll() is None:
            proc.terminate(); proc.wait(timeout=5)

spec = importlib.util.spec_from_file_location("vdfs_check", ROOT / "tools/vdfs_check.py")
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)
with IMAGE.open("rb") as disk:
    report = checker.check_image(disk.read())
if report["status"] != "clean" or report["version"] != 2:
    raise SystemExit(f"recovered image failed checker: {report.get('errors')}")
entry = next((f for f in report["files"] if f["path"] == "/usrs/guest/m18-crash-probe.bin"), None)
if entry is None or entry["sha256"] != hashlib.sha256(EXPECTED).hexdigest() or entry["size"] != len(EXPECTED):
    raise SystemExit("durably committed crash probe data was not replayed exactly")
(OUT / f"abrupt-replay-{RUN_ID}-fsck.json").write_text(json.dumps(report, indent=2) + "\n")
result = {
    "status": "PASS", "crash_mode": "SIGKILL QEMU after durable commit flush, before home writes",
    "seed_firmware": "BIOS", "recovery_firmware": "UEFI",
    "commit_marker": "[M18] DURABLE_COMMIT_CRASH_POINT_REACHED",
    "replay_marker": "[VDFS-JOURNAL] replay complete",
    "probe_path": entry["path"], "probe_size": entry["size"],
    "probe_sha256": entry["sha256"], "checker_status": report["status"],
    "serial_logs": [SERIAL.name, REPLAY_SERIAL.name],
    "image_sha256_after_recovery": hashlib.sha256(IMAGE.read_bytes()).hexdigest(),
}
(OUT / f"abrupt-replay-{RUN_ID}.json").write_text(json.dumps(result, indent=2) + "\n")
print(json.dumps(result, indent=2))

#!/usr/bin/env python3
"""Bounded M19.2-A QEMU verification; media and SATA disks are disposable/private."""
import os as _os
import sys as _sys
_sys.path.insert(0, _os.path.join(_os.getcwd(), "tools", "ci"))
from qemu_uefi import firmware_args
from pathlib import Path
import hashlib
import json
import re
import socket
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "milestone19.2-a1-artifacts" / "smp-tcg"
BIOS = ROOT / "milestone19.2-a1-artifacts" / "media" / "veyos-bios.img"
UEFI = ROOT / "milestone19.2-a1-artifacts" / "media" / "veyos-uefi.iso"


class Qmp:
    def __init__(self, path: Path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(3)
        self.sock.connect(str(path))
        self.file = self.sock.makefile("rwb", buffering=0)
        self.file.readline()
        self.call("qmp_capabilities")

    def call(self, command: str, arguments=None):
        data = {"execute": command}
        if arguments is not None:
            data["arguments"] = arguments
        self.file.write((json.dumps(data) + "\r\n").encode())
        while True:
            reply = json.loads(self.file.readline())
            if "return" in reply:
                return reply["return"]
            if "error" in reply:
                raise RuntimeError(f"QMP {command}: {reply['error']}")

    def type_command(self, command: str):
        keys = {" ": "spc", "/": "slash", "-": "minus", ".": "dot"}
        for char in command:
            self.call("human-monitor-command", {"command-line": f"sendkey {keys.get(char, char)}"})
            time.sleep(0.035)
        self.call("human-monitor-command", {"command-line": "sendkey ret"})

    def close(self):
        self.sock.close()


def log(path: Path) -> str:
    return path.read_text(errors="replace") if path.exists() else ""


def wait_for(predicate, timeout: float) -> bool:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.1)
    return predicate()


def ap_timers_seen(serial: Path, cpus: int) -> bool:
    text = log(serial)
    return all(
        f"[CPUINFO] logical={cpu} " in text
        and re.search(rf"\[SCHEDSTAT\] cpu={cpu} active=yes .*timer=[1-9][0-9]*", text) is not None
        for cpu in range(1, cpus)
    )


def run_case(firmware: str, cpus: int, *, disabled=False, gpu=False, sata=False, reset=False):
    tag = f"{firmware}-{cpus}" + ("-smp-off" if disabled else "") + ("-gpu" if gpu else "") + ("-sata" if sata else "")
    serial = OUT / "serial" / f"{tag}.log"
    qlog = OUT / "serial" / f"{tag}-qemu.log"
    stderr = OUT / "serial" / f"{tag}-stderr.log"
    sock = OUT / "serial" / f"{tag}.sock"
    sock.unlink(missing_ok=True)
    serial.write_bytes(b"")
    command = ["qemu-system-x86_64", "-machine", "pc" if firmware == "bios" else "q35",
               "-accel", "tcg", "-smp", f"cpus={cpus}", "-m", "128M", "-no-shutdown",
               "-display", "none", "-serial", f"file:{serial}", "-monitor", "none",
               "-qmp", f"unix:{sock},server=on,wait=off", "-d", "guest_errors", "-D", str(qlog)]
    if firmware == "bios":
        command += ["-drive", f"format=raw,file={BIOS},snapshot=on"]
    else:
        command += firmware_args(tag) + ["-boot", "order=d", "-cdrom", str(UEFI)]
    if disabled:
        command += ["-fw_cfg", "name=opt/veyos/smp-mode,string=off"]
    if gpu:
        command += ["-device", "virtio-gpu-pci,disable-legacy=on,xres=800,yres=600"]
    sentinel = None
    before_hash = None
    if sata:
        sentinel = OUT / f"{tag}-sentinel.img"
        if not sentinel.exists():
            with sentinel.open("wb") as f:
                f.truncate(64 * 1024 * 1024)
                f.seek(4096)
                f.write(b"VEYOS-M19.1-SATA-SENTINEL-v1\n")
        before_hash = hashlib.sha256(sentinel.read_bytes()).hexdigest()
        command += ["-device", "ich9-ahci,id=ahci", "-drive", f"id=sata0,file={sentinel},if=none,format=raw",
                    "-device", "ide-hd,drive=sata0,bus=ahci.0"]
    row = {"name": tag, "firmware": firmware, "vcpus": cpus, "scheduler_forced_off": disabled,
           "gpu": gpu, "sata_sentinel": str(sentinel.relative_to(ROOT)) if sentinel else None,
           "command": command, "serial_log": str(serial.relative_to(ROOT)),
           "qemu_log": str(qlog.relative_to(ROOT)), "status": "FAIL"}
    with stderr.open("w") as err:
        proc = subprocess.Popen(command, cwd=ROOT, stderr=err)
        qmp = None
        try:
            connect_deadline = time.monotonic() + 12
            while time.monotonic() < connect_deadline and proc.poll() is None:
                try:
                    qmp = Qmp(sock)
                    break
                except (FileNotFoundError, ConnectionRefusedError, TimeoutError, OSError):
                    time.sleep(0.1)
            if qmp is None:
                raise TimeoutError("QMP socket startup timeout")
            if not wait_for(lambda: "[SHELL] prompt ready" in log(serial), 45):
                raise TimeoutError("shell prompt not observed")
            row["qmp_cpus"] = qmp.call("query-cpus-fast")
            row["qmp_cpu_count"] = len(row["qmp_cpus"])
            qmp.type_command("cpuinfo")
            if not wait_for(lambda: log(serial).count("[SHELL] command: cpuinfo") >= 1, 10):
                raise TimeoutError("cpuinfo did not execute")
            qmp.type_command("schedstat")
            if not wait_for(lambda: log(serial).count("[SHELL] command: schedstat") >= 1, 10):
                raise TimeoutError("schedstat did not execute")
            if not wait_for(lambda: "[SCHEDSTAT] cpu=0 active=" in log(serial), 10):
                raise TimeoutError("schedstat output did not complete")
            if disabled:
                if cpus > 1 and not wait_for(lambda: "state=PARKED" in log(serial), 3):
                    raise TimeoutError("forced-off AP did not remain parked")
                row["scheduler_mode_verified"] = "forced-off/parked"
            elif cpus > 1:
                if not wait_for(lambda: ap_timers_seen(serial, cpus), 12):
                    raise TimeoutError("AP scheduler state/timer diagnostics missing")
                qmp.type_command("smptest")
                if not wait_for(lambda: "[SMP-TEST] PASS" in log(serial) or "[SMP-TEST] FAIL" in log(serial), 50):
                    raise TimeoutError("kernel worker test timed out")
                if "[SMP-TEST] PASS" not in log(serial):
                    raise RuntimeError("SMP kernel-worker validation reported failure")
                row["scheduler_mode_verified"] = "pinned-kernel-workers"
                stats_before = log(serial).count("[SCHEDSTAT] cpu=0 active=")
                qmp.type_command("schedstat")
                if not wait_for(lambda: log(serial).count("[SCHEDSTAT] cpu=0 active=") > stats_before, 12):
                    raise TimeoutError("post-worker scheduler statistics missing")
                if reset:
                    boots = log(serial).count("[KERN] _start reached")
                    prompts = log(serial).count("[SHELL] prompt ready")
                    qmp.call("system_reset")
                    if not wait_for(lambda: log(serial).count("[KERN] _start reached") > boots, 40):
                        raise TimeoutError("QMP reset did not reboot kernel")
                    if not wait_for(lambda: log(serial).count("[SHELL] prompt ready") > prompts, 15):
                        raise TimeoutError("shell failed after reset")
                    row["qmp_reset_recovery"] = True
            else:
                row["scheduler_mode_verified"] = "one-cpu-fallback"
            qmp.call("quit")
            qmp.close()
            qmp = None
            proc.wait(timeout=5)
            if sentinel:
                after_hash = hashlib.sha256(sentinel.read_bytes()).hexdigest()
                row["sata_sha256_before"] = before_hash
                row["sata_sha256_after"] = after_hash
                row["sata_sentinel_unchanged"] = before_hash == after_hash
            text = log(serial)
            row["vcl_ready"] = "[VCL] Ready" in text
            row["no_panic"] = "KERNEL PANIC" not in text and "panicked" not in text
            row["shell_prompt_count"] = text.count("[SHELL] prompt ready")
            row["status"] = "PASS" if (
                row.get("qmp_cpu_count") == cpus and row["vcl_ready"] and row["no_panic"]
                and (not sentinel or row["sata_sentinel_unchanged"])
            ) else "FAIL"
        except Exception as exc:
            row["reason"] = f"{type(exc).__name__}: {exc}"
            row["serial_tail"] = log(serial)[-5000:]
        finally:
            if qmp is not None:
                try:
                    qmp.call("quit")
                except Exception:
                    pass
                qmp.close()
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=4)
    return row


def main():
    (OUT / "serial").mkdir(parents=True, exist_ok=True)
    cases = []
    for firmware in ("bios", "uefi"):
        for cpus in (1, 2, 4):
            cases.append(run_case(firmware, cpus, reset=(cpus == 2)))
        cases.append(run_case(firmware, 2, disabled=True))
        cases.append(run_case(firmware, 2, gpu=True))
        cases.append(run_case(firmware, 2, sata=True))
    result = {"milestone": "M19.2-A-vcl-context-tcg", "environment": {"qemu": subprocess.check_output(
        ["qemu-system-x86_64", "--version"], text=True).splitlines()[0], "acceleration": "TCG",
        "ram_mib": 128, "media": "private M19.2-A BIOS image and UEFI ISO",
        "idle": "AP local LAPIC 1 kHz; CPU0 scheduler enabled only by smptest"},
        "cases": cases, "summary": {"pass": sum(x["status"] == "PASS" for x in cases),
        "fail": sum(x["status"] == "FAIL" for x in cases), "skip": 0}}
    (OUT / "tcg-regression-matrix.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result["summary"], sort_keys=True))
    if result["summary"]["fail"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()

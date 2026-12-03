#!/usr/bin/env python3
"""Bounded BIOS/UEFI 1/2/4-vCPU M19 startup and shell tests."""
import os as _os
import sys as _sys
_sys.path.insert(0, _os.path.join(_os.getcwd(), "tools", "ci"))
from qemu_uefi import firmware_args
from pathlib import Path
import json
import socket
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "milestone19.1-artifacts"
BIOS_IMAGE = ROOT / "milestone19.0-artifacts" / "veyos-bios.img"
UEFI_ISO = ROOT / "milestone19.0-artifacts" / "veyos-uefi.iso"


class Qmp:
    def __init__(self, path: Path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(2)
        self.sock.connect(str(path))
        self.file = self.sock.makefile("rwb", buffering=0)
        self.file.readline()
        self.call("qmp_capabilities")

    def call(self, command: str, arguments=None):
        message = {"execute": command}
        if arguments is not None:
            message["arguments"] = arguments
        self.file.write((json.dumps(message) + "\r\n").encode())
        while True:
            line = self.file.readline()
            if not line:
                raise RuntimeError("QMP connection closed")
            result = json.loads(line)
            if "return" in result:
                return result["return"]
            if "error" in result:
                raise RuntimeError(f"QMP {command}: {result['error']}")

    def type_command(self, command: str) -> None:
        key_names = {" ": "spc", "/": "slash", "-": "minus", ".": "dot"}
        for char in command:
            key = key_names.get(char, char)
            self.call("human-monitor-command", {"command-line": f"sendkey {key}"})
            time.sleep(0.04)
        self.call("human-monitor-command", {"command-line": "sendkey ret"})

    def close(self):
        self.sock.close()


def text_at(path: Path) -> str:
    try:
        return path.read_text(errors="replace")
    except FileNotFoundError:
        return ""


def wait_for(predicate, deadline: float, delay: float = 0.1) -> bool:
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(delay)
    return predicate()


def run_case(firmware: str, vcpus: int, reset_test: bool = False) -> dict:
    name = f"{firmware}-{vcpus}"
    if reset_test:
        name += "-reset"
    serial = OUT / "serial" / f"{name}.log"
    qemu_log = OUT / "serial" / f"{name}-qemu.log"
    stderr_path = OUT / "serial" / f"{name}-stderr.log"
    qmp_path = OUT / "serial" / f"{name}.sock"
    qmp_path.unlink(missing_ok=True)
    serial.write_bytes(b"")
    command = [
        "qemu-system-x86_64", "-machine", "pc" if firmware == "bios" else "q35",
        "-accel", "tcg", "-smp", f"cpus={vcpus}", "-m", "128M",
        "-no-shutdown", "-display", "none",
        "-serial", f"file:{serial}", "-monitor", "none",
        "-qmp", f"unix:{qmp_path},server=on,wait=off", "-d", "guest_errors",
        "-D", str(qemu_log),
    ]
    if firmware == "bios":
        command += ["-drive", f"format=raw,file={BIOS_IMAGE},snapshot=on"]
    else:
        command += firmware_args(name) + ["-boot", "order=d", "-cdrom", str(UEFI_ISO)]

    row = {"name": name, "firmware": firmware, "vcpus": vcpus,
           "command": command, "serial_log": str(serial.relative_to(ROOT)),
           "qemu_log": str(qemu_log.relative_to(ROOT)), "status": "FAIL"}
    with stderr_path.open("w") as stderr:
        process = subprocess.Popen(command, cwd=ROOT, stderr=stderr)
        qmp = None
        try:
            qmp_deadline = time.monotonic() + 10
            while time.monotonic() < qmp_deadline and process.poll() is None:
                try:
                    qmp = Qmp(qmp_path)
                    break
                except (FileNotFoundError, ConnectionRefusedError, TimeoutError, OSError):
                    time.sleep(0.1)
            if qmp is None:
                raise TimeoutError("QMP socket did not become ready")

            prompt_seen = wait_for(
                lambda: "[SHELL] prompt ready" in text_at(serial),
                time.monotonic() + 35,
            )
            if not prompt_seen:
                raise TimeoutError("interactive shell prompt not observed")
            row["startup_prompt"] = True
            row["cpu_reset_count_before"] = text_at(serial).count("[KERN] _start reached")
            qmp.type_command("cpuinfo")
            command_seen = wait_for(
                lambda: "[SHELL] command: cpuinfo" in text_at(serial)
                and all(f"[CPUINFO] logical={index} " in text_at(serial)
                        for index in range(vcpus)),
                time.monotonic() + 8,
            )
            if not command_seen:
                raise TimeoutError("cpuinfo command did not report all logical CPUs")
            row["cpuinfo_shell_command"] = True
            prompt_count_before_reset = text_at(serial).count("[SHELL] prompt ready")
            row["qmp_cpus"] = qmp.call("query-cpus-fast")
            row["qmp_cpu_count"] = len(row["qmp_cpus"])

            if reset_test:
                qmp.call("system_reset")
                reset_seen = wait_for(
                    lambda: text_at(serial).count("[KERN] _start reached")
                    > row["cpu_reset_count_before"],
                    time.monotonic() + 35,
                )
                if not reset_seen:
                    raise TimeoutError("QMP system_reset did not reach a second kernel entry")
                row["qmp_reset_reboot"] = True
                rebooted_prompt = wait_for(
                    lambda: text_at(serial).count("[SHELL] prompt ready") > prompt_count_before_reset,
                    time.monotonic() + 15,
                )
                if not rebooted_prompt:
                    raise TimeoutError("shell did not return after QMP reset")
                qmp.type_command("cpuinfo")
                if not wait_for(
                    lambda: text_at(serial).count("[SHELL] command: cpuinfo") >= 2
                    and all(text_at(serial).count(f"[CPUINFO] logical={index} ") >= 2
                            for index in range(vcpus)),
                    time.monotonic() + 8,
                ):
                    raise TimeoutError("cpuinfo shell command failed after reset")

            log = text_at(serial)
            entry_count = log.count("[SMP:AP] Rust long-mode entry")
            expected_aps = vcpus - 1
            expected_boots = 2 if reset_test else 1
            row["ap_long_mode_entries"] = entry_count
            row["ap_entries_expected"] = expected_aps
            row["boot_entries_expected"] = expected_boots
            row["ap_cpuinfo_parked"] = all(
                f"[CPUINFO] logical={index} apic={index} state=PARKED" in log
                for index in range(1, vcpus)
            )
            row["bsp_cpuinfo_online"] = "[CPUINFO] logical=0 apic=0 state=ONLINE" in log
            row["vcl_ready"] = "[VCL] Ready" in log
            row["no_kernel_panic"] = "PANIC" not in log and "panicked" not in log
            row["shell_prompt_count"] = log.count("[SHELL] prompt ready")
            row["boot_entries"] = log.count("[KERN] _start reached")
            row["acpi_rsdp_handoff"] = (
                firmware == "bios" or "ACPI RSDP captured from configuration table" in log
            )
            row["madt_cpu_count_seen"] = f"enabled ACPI CPUs={vcpus}" in log
            if (
                row["ap_long_mode_entries"] >= expected_aps * expected_boots
                and row["ap_cpuinfo_parked"]
                and row["bsp_cpuinfo_online"]
                and row["vcl_ready"]
                and row["no_kernel_panic"]
                and row["acpi_rsdp_handoff"]
                and row["madt_cpu_count_seen"]
                and row["qmp_cpu_count"] == vcpus
            ):
                row["status"] = "PASS"
            else:
                row["status"] = "FAIL"
            row["reason"] = "all expected CPUs reached shell-visible topology checks" if row["status"] == "PASS" else "one or more boot/topology checks failed"
        except Exception as error:  # preserve per-case evidence and continue the matrix
            row["reason"] = f"{type(error).__name__}: {error}"
            row["serial_tail"] = text_at(serial)[-4000:]
        finally:
            if qmp is not None:
                try:
                    qmp.call("quit")
                except Exception:
                    process.terminate()
                qmp.close()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=3)
    return row


def main() -> None:
    (OUT / "serial").mkdir(parents=True, exist_ok=True)
    cases = [
        run_case(firmware, cpus, reset_test=(cpus == 2))
        for firmware in ("bios", "uefi")
        for cpus in (1, 2, 4)
    ]
    result = {
        "milestone": "M19.0",
        "environment": {
            "qemu": subprocess.check_output(["qemu-system-x86_64", "--version"], text=True).splitlines()[0],
            "acceleration": "TCG",
            "ram_mib": 128,
            "disk_mode": "BIOS disposable image with snapshot=on; UEFI ISO read-only",
        },
        "cases": cases,
        "summary": {
            "pass": sum(case["status"] == "PASS" for case in cases),
            "fail": sum(case["status"] == "FAIL" for case in cases),
            "skip": 0,
        },
    }
    (OUT / "regression-matrix.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result["summary"], sort_keys=True))
    if result["summary"]["fail"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()

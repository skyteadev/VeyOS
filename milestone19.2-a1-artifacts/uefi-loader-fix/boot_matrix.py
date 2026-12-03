#!/usr/bin/env python3
"""Bounded BIOS/UEFI 1/2/4-vCPU boot checks under explicitly named accelerators."""
import os as _os
import sys as _sys
_sys.path.insert(0, _os.path.join(_os.getcwd(), "tools", "ci"))
from qemu_uefi import firmware_args
from pathlib import Path
import json
import re
import subprocess
import time
import os

ROOT = Path(__file__).resolve().parents[2]
ART = ROOT / "milestone19.2-a1-artifacts" / "uefi-loader-fix"
MEDIA = ROOT / "milestone19.2-a1-artifacts" / "media"
SERIAL = ART / "serial"
QEMU = "qemu-system-x86_64"

def main():
    SERIAL.mkdir(parents=True, exist_ok=True)
    cases = []
    accelerators = os.environ.get("VEYOS_QEMU_ACCELS", "tcg,thread=multi").split()
    cpus = [int(value) for value in os.environ.get("VEYOS_QEMU_CPUS", "1 2 4").split()]
    if not accelerators or any(value not in ("kvm", "tcg", "tcg,thread=multi") for value in accelerators):
        raise SystemExit("VEYOS_QEMU_ACCELS must contain kvm, tcg, or tcg,thread=multi")
    if any(value not in (1, 2, 4) for value in cpus):
        raise SystemExit("VEYOS_QEMU_CPUS supports only 1, 2, and 4")
    for accel in accelerators:
        for firmware in ("bios", "uefi"):
            for cpu_count in cpus:
                tag = f"{firmware}-{accel.replace(',', '-')}-{cpu_count}"
                serial = SERIAL / f"matrix-{tag}.log"
                stderr = SERIAL / f"matrix-{tag}-stderr.log"
                serial.write_bytes(b"")
                stderr.write_bytes(b"")
                command = [QEMU, "-machine", "pc" if firmware == "bios" else "q35",
                           "-accel", accel, "-smp", f"cpus={cpu_count}", "-m", "128M",
                           "-no-reboot", "-no-shutdown", "-display", "none",
                           "-serial", f"file:{serial}", "-monitor", "none"]
                if firmware == "bios":
                    command += ["-drive", f"format=raw,file={MEDIA / 'veyos-bios.img'},snapshot=on"]
                else:
                    command += firmware_args(tag) + ["-boot", "order=d", "-cdrom", str(MEDIA / "veyos-uefi.iso")]
                row = {"name": tag, "firmware": firmware, "accelerator": accel,
                       "vcpus": cpu_count, "cpu_model": "QEMU default", "command": command,
                       "serial_log": str(serial.relative_to(ROOT)), "status": "FAIL"}
                start = time.monotonic()
                try:
                    with stderr.open("w") as err:
                        proc = subprocess.Popen(command, cwd=ROOT, stdout=subprocess.DEVNULL, stderr=err)
                    end = start + 55
                    while time.monotonic() < end:
                        text = serial.read_text(errors="replace") if serial.exists() else ""
                        if "[SHELL] prompt ready" in text:
                            break
                        if proc.poll() is not None:
                            row["qemu_exit"] = proc.returncode
                            break
                        time.sleep(0.1)
                    text = serial.read_text(errors="replace") if serial.exists() else ""
                    row["elapsed_seconds"] = round(time.monotonic() - start, 3)
                    row["shell_prompt"] = "[SHELL] prompt ready" in text
                    row["vcl_ready"] = "[VCL] Ready" in text
                    row["kernel_entry"] = "[KERN] _start reached" in text
                    row["ap_online_ids"] = [int(cpu) for cpu in re.findall(
                        r"\[SMP\] CPU(\d+) APIC=\d+ scheduler initialized and acknowledged", text)]
                    row["ap_online_events"] = len(row["ap_online_ids"])
                    row["serial_tail"] = text[-1800:]
                    if proc.poll() is None:
                        proc.terminate()
                        try: proc.wait(timeout=3)
                        except subprocess.TimeoutExpired: proc.kill(); proc.wait(timeout=3)
                    row["ap_startup_ok"] = row["ap_online_events"] == cpu_count - 1
                    row["status"] = "PASS" if row["shell_prompt"] and row["vcl_ready"] and row["kernel_entry"] and row["ap_startup_ok"] else "FAIL"
                except Exception as exc:
                    row["reason"] = f"{type(exc).__name__}: {exc}"
                cases.append(row)
                print(f"{tag}: {row['status']}", flush=True)
    result = {"qemu_version": subprocess.check_output([QEMU, "--version"], text=True).splitlines()[0],
              "ovmf": {"mode": "pflash" if os.environ.get("OVMF_CODE") else "combined",
                       "code": os.environ.get("OVMF_CODE"),
                       "vars_template": os.environ.get("OVMF_VARS"),
                       "combined": os.environ.get("OVMF")}, "cases": cases,
              "summary": {"pass": sum(c["status"] == "PASS" for c in cases),
                          "fail": sum(c["status"] == "FAIL" for c in cases), "skip": 0}}
    (ART / "boot-matrix.json").write_text(json.dumps(result, indent=2) + "\n")
    if result["summary"]["fail"]: raise SystemExit(1)
if __name__ == "__main__": main()

#!/usr/bin/env python3
"""Bounded BIOS/UEFI shell tests with optional modern VirtIO-GPU."""
import os as _os
import sys as _sys
_sys.path.insert(0, _os.path.join(_os.getcwd(), "tools", "ci"))
from qemu_uefi import firmware_args
import json
import pathlib
import re
import socket
import subprocess
import time

ROOT = pathlib.Path.cwd()
OUT = ROOT / "milestone19.2-a1-artifacts" / "g31"
SHOTS = OUT / "screenshots"
SHOTS.mkdir(parents=True, exist_ok=True)


def run(firmware, virtio):
    name = f"{firmware}-{'virtio' if virtio else 'fallback'}"
    serial = OUT / f"{name}-serial.log"
    qmp = OUT / f"{name}.sock"
    if qmp.exists():
        qmp.unlink()
    serial.write_bytes(b"")
    cmd = ["qemu-system-x86_64", "-m", "128M", "-display", "none", "-serial",
           f"file:{serial}", "-qmp", f"unix:{qmp},server=on,wait=off", "-no-shutdown"]
    if firmware == "bios":
        cmd += ["-drive", "format=raw,file=milestone19.2-a1-artifacts/media/veyos-bios.img,index=0,media=disk,snapshot=on"]
    else:
        cmd += firmware_args(f"{firmware}-{int(virtio)}") + ["-boot", "order=d", "-cdrom", "milestone19.2-a1-artifacts/media/veyos-uefi.iso"]
    if virtio:
        cmd += ["-device", "virtio-gpu-pci,id=vgpu,disable-legacy=on,xres=1280,yres=720"]
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL,
                            stderr=(OUT / f"{name}-qemu.log").open("w"))
    sock = None
    try:
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            data = serial.read_bytes()
            marker = b"[SHELL] prompt ready"
            if marker in data:
                break
            if proc.poll() is not None:
                raise RuntimeError(f"{name}: QEMU exited early")
            time.sleep(.1)
        else:
            raise RuntimeError(f"{name}: shell prompt timed out; tail={data[-1200:]!r}")

        sock = socket.socket(socket.AF_UNIX)
        sock.settimeout(5)
        sock.connect(str(qmp))
        stream = sock.makefile("rwb")
        stream.readline()

        def qcall(method, arguments=None):
            msg = {"execute": method}
            if arguments is not None:
                msg["arguments"] = arguments
            stream.write((json.dumps(msg) + "\n").encode())
            stream.flush()
            while True:
                line = stream.readline()
                if not line:
                    raise RuntimeError(f"{name}: QMP closed during {method}")
                obj = json.loads(line)
                if "return" in obj or "error" in obj:
                    return obj

        qcall("qmp_capabilities")

        def capture(path):
            if virtio:
                result = qcall("human-monitor-command", {
                    "command-line": f"screendump {path} -f ppm vgpu 0"
                })
                if result.get("error"):
                    raise RuntimeError(f"{name}: VirtIO display capture failed: {result}")
            else:
                qcall("screendump", {"filename": str(path)})

        def wait_prompts(count):
            until = time.monotonic() + 12
            while time.monotonic() < until:
                if serial.read_bytes().count(b"[SHELL] prompt ready") >= count:
                    return
                time.sleep(.1)
            raise RuntimeError(f"{name}: prompt count {count} timed out")

        def command(text):
            for ch in text:
                qcall("human-monitor-command", {"command-line": "sendkey " + ("spc" if ch == " " else ch)})
                time.sleep(.07)
            qcall("human-monitor-command", {"command-line": "sendkey ret"})
            time.sleep(.15)

        capture(SHOTS / f"{name}-boot.ppm")
        command("help")
        wait_prompts(2)
        command("echo g3shell")
        wait_prompts(3)
        qcall("stop")
        capture(SHOTS / f"{name}-shell.ppm")
        qcall("cont")
        command("clear")
        wait_prompts(4)
        command("gfxrefresh")
        wait_prompts(5)
        command("gfxirq")
        wait_prompts(6)
        command("gfxbench")
        wait_prompts(7)
        command("gfxirq poll")
        wait_prompts(8)
        command("gfxbench")
        wait_prompts(9)
        command("gfxirq")
        wait_prompts(10)
        info_pci = qcall("human-monitor-command", {"command-line": "info pci"}).get("return", "")
        registers = qcall("human-monitor-command", {"command-line": "info registers"}).get("return", "")
        qcall("stop")
        capture(SHOTS / f"{name}-final.ppm")
        before_reset = serial.read_bytes()
        old_prompts = before_reset.count(b"[SHELL] prompt ready")
        old_gpu_inits = before_reset.count(b"[G1] VirtIO-GPU 2D initialized:")
        old_irq_inits = before_reset.count(b"[G31] VirtIO-GPU MSI-X enabled vector=0x41")
        old_vcl_ready = before_reset.count(b"[VCL] Ready")
        qcall("cont")
        qcall("system_reset")
        reboot_deadline = time.monotonic() + 35
        reboot_data = b""
        while time.monotonic() < reboot_deadline:
            reboot_data = serial.read_bytes()
            prompt_recovered = reboot_data.count(b"[SHELL] prompt ready") > old_prompts
            gpu_recovered = (not virtio) or (
                reboot_data.count(b"[G1] VirtIO-GPU 2D initialized:") > old_gpu_inits
                and reboot_data.count(b"[G31] VirtIO-GPU MSI-X enabled vector=0x41") > old_irq_inits
            )
            fallback_recovered = virtio or reboot_data.count(b"[VCL] Ready") > old_vcl_ready
            if prompt_recovered and gpu_recovered and fallback_recovered:
                break
            if proc.poll() is not None:
                raise RuntimeError(f"{name}: QEMU exited during system_reset")
            time.sleep(.1)
        else:
            raise RuntimeError(f"{name}: shell/device did not recover after system_reset")
        qcall("stop")
        capture(SHOTS / f"{name}-reboot.ppm")
        data = serial.read_bytes()
        state = {
            "name": name,
            "firmware": firmware,
            "virtio_requested": virtio,
            "qemu_command": cmd,
            "shell_prompt": b"[SHELL] prompt ready" in data,
            "help_command": b"[SHELL] command: help" in data,
            "echo_command": b"[SHELL] command: echo g3shell" in data,
            "clear_command": b"[SHELL] command: clear" in data,
            "gfxrefresh_command": b"[SHELL] command: gfxrefresh" in data,
            "gfxirq_command": b"[SHELL] command: gfxirq" in data,
            "msix_configured": b"[G31] VirtIO-GPU MSI-X enabled vector=0x41" in data,
            "msix_reinitialized": data.count(b"[G31] VirtIO-GPU MSI-X enabled vector=0x41") > old_irq_inits,
            "irq_handler_received": b"irq_completed=" in data and any(int(m) > 0 for m in re.findall(rb"irq_completed=(\d+)", data)),
            "scheduler_waiter_resumed": any(int(m) > 0 for m in re.findall(rb"waiter_resumed=(\d+)", data)),
            "scheduler_wakeup_enqueued": any(int(m) > 0 for m in re.findall(rb"scheduler_wakeups=(\d+)", data)),
            "used_ring_advanced_by_irq": any(int(m) > 0 for m in re.findall(rb"used_advance=(\d+)", data)),
            "irq_benchmark": b"[G31-BENCH] mode=MSI-X" in data,
            "poll_benchmark": b"[G31-BENCH] mode=polling" in data,
            "polling_fallback_used": b"[G31-IRQ] mode=polling" in data and any(int(m) > 0 for m in re.findall(rb"poll_completed=(\d+)", data)),
            "gfxbench_command": b"[SHELL] command: gfxbench" in data,
            "calibrated_benchmark": b"[G2-BENCH] freq_hz=" in data,
            "reboot_recovered": data.count(b"[SHELL] prompt ready") > old_prompts,
            "virtio_reinitialized": (not virtio) or data.count(b"[G1] VirtIO-GPU 2D initialized:") >= 2,
            "no_panic": b"KERNEL PANIC" not in data and b"PANIC" not in data,
            "virtio_initialized": b"[G1] VirtIO-GPU 2D initialized:" in data,
            "virtio_surface_active": b"[GFX] VirtIO-GPU surface active" in data,
            "fallback_reported": b"[G1] VirtIO-GPU unavailable:" in data,
            "gop_active": b"[GFX] framebuffer active:" in data,
            "selected_mode": re.findall(rb"\[G1\] VirtIO-GPU 2D initialized: ([^\r\n]+)", data)[-1].decode(errors="replace") if b"[G1] VirtIO-GPU 2D initialized:" in data else None,
            "metrics": [line.decode(errors="replace") for line in data.splitlines() if b"[G1-METRIC]" in line],
            "pci_info_contains_virtio": "pci device 1af4:1050" in info_pci.lower(),
            "pci_info": info_pci,
            "screenshots": [f"screenshots/{name}-{suffix}.ppm" for suffix in ("boot", "shell", "final", "reboot")],
            "registers": registers,
        }
        (OUT / f"{name}-state.json").write_text(json.dumps(state, indent=2) + "\n")
        qcall("quit")
        proc.wait(timeout=5)
        stream.close()
        sock.close()
        print(json.dumps(state), flush=True)
        base = all(state[k] for k in ("shell_prompt", "help_command", "echo_command", "clear_command", "gfxrefresh_command", "gfxirq_command", "gfxbench_command", "no_panic", "reboot_recovered"))
        if virtio:
            return base and state["calibrated_benchmark"] and state["msix_configured"] and state["msix_reinitialized"] and state["irq_handler_received"] and state["scheduler_waiter_resumed"] and state["scheduler_wakeup_enqueued"] and state["used_ring_advanced_by_irq"] and state["irq_benchmark"] and state["poll_benchmark"] and state["polling_fallback_used"] and state["virtio_initialized"] and state["virtio_surface_active"] and state["virtio_reinitialized"] and state["pci_info_contains_virtio"]
        if firmware == "uefi":
            return base and state["fallback_reported"] and state["gop_active"]
        return base and state["fallback_reported"]
    finally:
        if sock:
            try:
                sock.close()
            except OSError:
                pass
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=5)


results = [run(firmware, virtio) for firmware in ("bios", "uefi") for virtio in (False, True)]
raise SystemExit(0 if all(results) else 1)

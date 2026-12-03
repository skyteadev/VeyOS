#!/usr/bin/env python3
"""Bounded G0.2 QEMU smoke tests; writes logs and screenshots only here."""
import json
import pathlib
import re
import socket
import subprocess
import sys
import time

ROOT = pathlib.Path.cwd()
sys.path.insert(0, str(ROOT / "tools" / "ci"))
from qemu_uefi import firmware_args
OUT = ROOT / "graphics-g0.2-artifacts"
SHOTS = OUT / "screenshots"
SHOTS.mkdir(parents=True, exist_ok=True)


def test_case(name, firmware, accelerator="tcg,thread=multi", xhci=True, vcpu=1):
    serial = OUT / f"{name}-serial.log"
    qmp = pathlib.Path("/tmp") / f"veyos-g02-{name}.sock"
    stderr = OUT / f"{name}-qemu.log"
    if qmp.exists():
        qmp.unlink()
    serial.write_bytes(b"")
    cmd = ["qemu-system-x86_64", "-accel", accelerator, "-smp", str(vcpu), "-m", "128M",
           "-display", "none", "-serial", f"file:{serial}", "-qmp",
           f"unix:{qmp},server=on,wait=off", "-no-reboot", "-no-shutdown"]
    if firmware == "bios":
        cmd += ["-drive", "format=raw,file=build/veyos.img,index=0,media=disk,snapshot=on"]
    else:
        cmd += firmware_args(name) + ["-boot", "order=d", "-cdrom", "build/veyos.iso"]
    if xhci:
        cmd += ["-device", "qemu-xhci,id=xhci", "-device", "usb-kbd,bus=xhci.0"]

    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=stderr.open("w"))
    result = {"name": name, "firmware": firmware, "accelerator": accelerator,
              "vcpu": vcpu, "xhci_device": xhci, "qemu_command": cmd}
    try:
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            data = serial.read_bytes()
            if b"[SHELL] prompt ready" in data:
                break
            if proc.poll() is not None:
                raise RuntimeError(f"{name}: QEMU exited ({proc.returncode})")
            time.sleep(.1)
        else:
            raise RuntimeError(f"{name}: shell prompt timeout")

        sock = socket.socket(socket.AF_UNIX)
        sock.settimeout(5)
        sock.connect(str(qmp))
        stream = sock.makefile("rwb")
        stream.readline()

        def qcall(method, args=None):
            request = {"execute": method}
            if args is not None:
                request["arguments"] = args
            stream.write((json.dumps(request) + "\n").encode())
            stream.flush()
            while True:
                line = stream.readline()
                if not line:
                    raise RuntimeError(f"{name}: QMP closed during {method}")
                response = json.loads(line)
                if "return" in response or "error" in response:
                    return response

        qcall("qmp_capabilities")
        qcall("screendump", {"filename": str(SHOTS / f"{name}-boot.ppm")})

        def send_command(text):
            # Empty-line backspace is harmless and removes any stale key event
            # left by firmware/USB enumeration before the first command.
            qcall("human-monitor-command", {"command-line": "sendkey backspace"})
            time.sleep(.08)
            for ch in text:
                key = {" ": "spc", "/": "slash", "-": "minus", ".": "dot"}.get(ch, ch)
                qcall("human-monitor-command", {"command-line": "sendkey " + key})
                time.sleep(.06)
            qcall("human-monitor-command", {"command-line": "sendkey ret"})

        commands = ["kbdstat", "usb scan", "gfxinfo", "gfxbench", "dmesg", "help"]
        for command in commands:
            send_command(command)
            # Wait for the command's serial marker and following prompt. The
            # wait is bounded and does not assume a fixed redraw speed.
            until = time.monotonic() + 40
            encoded = ("[SHELL] command: " + command).encode()
            while time.monotonic() < until:
                data = serial.read_bytes()
                if encoded in data and data.count(b"[SHELL] prompt ready") >= commands.index(command) + 2:
                    break
                time.sleep(.1)
            else:
                qcall("stop")
                result["timeout_registers"] = qcall("human-monitor-command", {"command-line": "info registers"}).get("return", "")
                result["timeout_serial_tail"] = serial.read_bytes()[-2048:].decode(errors="replace")
                raise RuntimeError(f"{name}: command/prompt timeout for {command!r}")
        for key in ("pgup", "pgdn", "end"):
            qcall("human-monitor-command", {"command-line": "sendkey " + key})
            time.sleep(.2)
        qcall("screendump", {"filename": str(SHOTS / f"{name}-scrollback.ppm")})
        qcall("stop")
        result["registers"] = qcall("human-monitor-command", {"command-line": "info registers"}).get("return", "")
        result["usb_devices"] = qcall("human-monitor-command", {"command-line": "info usb"}).get("return", "")
        result["qemu_status"] = qcall("query-status").get("return", {})
        qcall("quit")
        proc.wait(timeout=5)
        stream.close()
        sock.close()
        data = serial.read_bytes()
        result.update({
            "status": "PASS" if (
                b"[SHELL] prompt ready" in data
                and all(("[SHELL] command: " + c).encode() in data for c in commands)
                and b"PANIC" not in data and b"panicked" not in data
                and (not xhci or (b"xHCI controller detected" in data and b"[KERN] usb_keyboard=ready" in data))
                and (xhci or b"[KERN] usb_keyboard=missing" in data)
            ) else "FAIL",
            "shell_prompt": b"[SHELL] prompt ready" in data,
            "commands_observed": {c: ("[SHELL] command: " + c).encode() in data for c in commands},
            "xhci_detected": b"xHCI controller detected" in data,
            "xhci_port_count": [x.decode(errors="replace") for x in re.findall(rb"MaxPorts: ([0-9]+)", data)],
            "usb_keyboard_enumerated": b"[KERN] usb_keyboard=ready" in data,
            "usb_completion_failures": data.count(b"Enable Slot failed"),
            "gfxinfo_observed": b"[SHELL] command: gfxinfo" in data,
            "framebuffer_info_observed": b"Active software display:" in data or b"no framebuffer (VGA text fallback)" in data,
            "gfxbench_observed": b"[G02-BENCH]" in data,
            "no_panic": b"PANIC" not in data and b"panicked" not in data,
            "serial_log": str(serial.relative_to(ROOT)),
            "screenshot": str((SHOTS / f"{name}-boot.ppm").relative_to(ROOT)),
        })
        (OUT / f"{name}-result.json").write_text(json.dumps(result, indent=2) + "\n")
        return result
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=5)


if __name__ == "__main__":
    cases = [
        ("bios-tcg-xhci", "bios", "tcg,thread=multi", True),
        ("uefi-tcg-xhci", "uefi", "tcg,thread=multi", True),
        ("bios-tcg-fallback", "bios", "tcg,thread=multi", False),
        ("uefi-tcg-fallback", "uefi", "tcg,thread=multi", False),
    ]
    if "--kvm" in sys.argv:
        cases += [
            ("bios-kvm-xhci", "bios", "kvm", True),
            ("uefi-kvm-xhci", "uefi", "kvm", True),
        ]
    if "--smp-matrix" in sys.argv:
        for firmware in ("bios", "uefi"):
            for vcpu in (2, 4):
                cases.append((f"{firmware}-tcg-{vcpu}cpu-xhci", firmware,
                              "tcg,thread=multi", True, vcpu))
        for firmware in ("bios", "uefi"):
            if "--kvm" in sys.argv:
                cases.append((f"{firmware}-kvm-4cpu-xhci", firmware, "kvm", True, 4))
    selected = {arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--case=")}
    if selected:
        cases = [case for case in cases if case[0] in selected]
    outcomes = []
    for args in cases:
        try:
            outcomes.append(test_case(*args))
            print(json.dumps(outcomes[-1]), flush=True)
        except Exception as exc:
            outcomes.append({"name": args[0], "firmware": args[1], "accelerator": args[2],
                             "status": "FAIL", "error": repr(exc)})
            print(json.dumps(outcomes[-1]), flush=True)
    (OUT / "smoke-results.json").write_text(json.dumps(outcomes, indent=2) + "\n")
    if any(x.get("status") != "PASS" for x in outcomes):
        sys.exit(1)

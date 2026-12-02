#!/usr/bin/env python3
"""Bounded BIOS VGA and UEFI GOP console smoke tests with QMP screenshots."""
import json, pathlib, re, socket, subprocess, time, sys
ROOT = pathlib.Path.cwd()
OUT = ROOT / 'graphics-g0.1-artifacts'
SHOTS = OUT / 'screenshots'
SHOTS.mkdir(parents=True, exist_ok=True)
OVMF = '/usr/share/edk2/x64/OVMF.4m.fd'


def run(name, firmware):
    serial = OUT / f'{name}-serial.log'
    qmp = OUT / f'{name}.sock'
    image = SHOTS / f'{name}.ppm'
    if qmp.exists(): qmp.unlink()
    serial.write_bytes(b'')
    cmd = ['qemu-system-x86_64', '-m', '128M', '-display', 'none', '-serial', f'file:{serial}', '-qmp', f'unix:{qmp},server=on,wait=off', '-no-reboot', '-no-shutdown']
    if firmware == 'bios':
        cmd += ['-drive', 'format=raw,file=build/veyos.img,index=0,media=disk,snapshot=on']
    else:
        cmd += ['-bios', OVMF, '-cdrom', 'graphics-g0.1-artifacts/iso/veyos.iso']
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=(OUT / f'{name}-qemu.log').open('w'))
    try:
        deadline = time.monotonic() + 35
        while time.monotonic() < deadline:
            data = serial.read_bytes()
            if b'[SHELL] prompt ready' in data: break
            if proc.poll() is not None: raise RuntimeError(f'{name}: QEMU exited early')
            time.sleep(.1)
        else: raise RuntimeError(f'{name}: shell prompt timeout')

        sock = socket.socket(socket.AF_UNIX); sock.settimeout(5); sock.connect(str(qmp))
        stream = sock.makefile('rwb'); stream.readline()
        def qcall(method, arguments=None):
            msg = {'execute': method}
            if arguments is not None: msg['arguments'] = arguments
            stream.write((json.dumps(msg) + '\n').encode()); stream.flush()
            while True:
                line = stream.readline()
                if not line: raise RuntimeError(f'{name}: QMP closed during {method}')
                obj = json.loads(line)
                if 'return' in obj or 'error' in obj: return obj
        qcall('qmp_capabilities')
        def wait_prompts(count):
            until = time.monotonic() + 12
            while time.monotonic() < until:
                if serial.read_bytes().count(b'[SHELL] prompt ready') >= count: return
                time.sleep(.1)
            raise RuntimeError(f'{name}: prompt count {count} timeout')

        def type_command(text):
            for ch in text:
                key = 'spc' if ch == ' ' else ch
                qcall('human-monitor-command', {'command-line': 'sendkey ' + key})
                time.sleep(.15)
            qcall('human-monitor-command', {'command-line': 'sendkey ret'})
            time.sleep(.3)

        # Preserve the boot-status viewport before interactive commands scroll it.
        boot_capture = SHOTS / f'{name}-boot.ppm'
        qcall('screendump', {'filename': str(boot_capture)})

        type_command('help')
        wait_prompts(2)
        for ch in 'echo backspacex':
            qcall('human-monitor-command', {'command-line': 'sendkey ' + ('spc' if ch == ' ' else ch)})
            time.sleep(.15)
        qcall('human-monitor-command', {'command-line': 'sendkey backspace 10'}); time.sleep(.25)
        qcall('human-monitor-command', {'command-line': 'sendkey ret'}); wait_prompts(3)
        for ch in 'echo':
            qcall('human-monitor-command', {'command-line': 'sendkey ' + ch}); time.sleep(.15)
        qcall('human-monitor-command', {'command-line': 'sendkey tab'}); time.sleep(.1)
        for ch in 'tabbed':
            qcall('human-monitor-command', {'command-line': 'sendkey ' + ch}); time.sleep(.15)
        qcall('human-monitor-command', {'command-line': 'sendkey ret'}); wait_prompts(4)
        # Long help output scrolls; retain a separate capture, then clear to verify the branded header.
        qcall('stop')
        qcall('screendump', {'filename': str(SHOTS / f'{name}-scroll.ppm')})
        qcall('cont')
        type_command('clear')
        end = time.monotonic() + 8
        while time.monotonic() < end:
            data = serial.read_bytes()
            if b'[SHELL] command: clear' in data and data.count(b'[SHELL] prompt ready') >= 5: break
            time.sleep(.1)
        state = {
            'name': name,
            'firmware': firmware,
            'qemu_command': cmd,
            'prompt': b'[SHELL] prompt ready' in data,
            'shell_help_input': b'[SHELL] command: help' in data,
            'shell_echo_input': b'[SHELL] command: echo backspace' in data,
            'scroll_capture_created': (SHOTS / f'{name}-scroll.ppm').is_file(),
            'console_text_selftest': b'[GFX-TEST] 12x24/ANSI/cursor/viewport/scroll PASS' in data,
            'viewport_scroll_selftest': b'[GFX-TEST] pitch/clipping/shadow/direct/viewport-scroll PASS' in data,
            'backspace_edit': b'[SHELL] command: echo backspace' in data and b'backspaceXX' not in data,
            'tab_edit': b'tabbed' in data,
            'clear_command': b'[SHELL] command: clear' in data,
            'no_panic': b'PANIC' not in data and b'panicked' not in data,
            'framebuffer_active': b'[GFX] framebuffer active:' in data,
            'selected_gop': re.findall(rb'\[UEFI\] GOP selected ([^\r\n]+)', data)[-1].decode(errors='replace') if firmware == 'uefi' and re.findall(rb'\[UEFI\] GOP selected ([^\r\n]+)', data) else None,
            'screen_capture': str(image.relative_to(ROOT)),
            'boot_capture': str(boot_capture.relative_to(ROOT)),
        }
        qcall('stop')
        qcall('screendump', {'filename': str(image)})
        state['registers'] = qcall('human-monitor-command', {'command-line':'info registers'}).get('return','')
        (OUT / f'{name}-state.json').write_text(json.dumps(state, indent=2) + '\n')
        qcall('quit'); proc.wait(timeout=4)
        stream.close(); sock.close()
        print(json.dumps(state), flush=True)
        if not all(state[k] for k in ['prompt','shell_help_input','shell_echo_input','backspace_edit','tab_edit','clear_command','no_panic','scroll_capture_created','console_text_selftest','viewport_scroll_selftest']): return False
        if firmware == 'uefi' and (not state['framebuffer_active'] or not state['selected_gop']): return False
        if firmware == 'bios' and state['framebuffer_active']: return False
        return True
    finally:
        if proc.poll() is None: proc.terminate(); proc.wait(timeout=4)

ok_bios = run('bios-vga', 'bios')
ok_uefi = run('uefi-gop', 'uefi')
if not (ok_bios and ok_uefi): sys.exit(1)

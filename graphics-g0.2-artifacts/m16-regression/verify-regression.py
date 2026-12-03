#!/usr/bin/env python3
"""Bounded QMP boot/input/reboot test; only writes its own disposable image."""
import os as _os
import sys as _sys
_sys.path.insert(0, _os.path.join(_os.getcwd(), "tools", "ci"))
from qemu_uefi import firmware_args
import subprocess,socket,json,time,pathlib,hashlib,sys,re
root=pathlib.Path.cwd(); out=root/'graphics-g0.2-artifacts/m16-regression'
def digest(p):
 h=hashlib.sha256()
 with p.open('rb') as f:
  for b in iter(lambda:f.read(1024*1024),b''):h.update(b)
 return h.hexdigest()
disk=out/'disposable-sata.img'
if not disk.exists():
 with disk.open('xb') as f:
  # Nonzero sentinel at EVERY sector, including LBA 100 and filesystem headers.
  for i in range(131072):f.write(hashlib.sha256(str(i).encode()).digest()*16)
before=digest(disk)
results=[]
names=sys.argv[1:] or ['bios','bios-sata','uefi','uefi-sata','bios-sata-reboot','uefi-sata-reboot','bios-max','uefi-max','bios-sata-max','uefi-sata-max','bios-native','uefi-native','bios-sata-native-max','uefi-sata-native-max','bios-nofile','uefi-nofile']
for name in names:
 sock=pathlib.Path('/tmp/veyos-m19a1-'+name+'.sock');log=out/(name+'-serial.log')
 if sock.exists():sock.unlink()
 log.write_bytes(b'')
 args=['qemu-system-x86_64','-accel','kvm','-m','128M','-display','none','-serial',f'file:{log}','-qmp',f'unix:{sock},server=on,wait=off','-no-reboot','-no-shutdown','-d','guest_errors','-D',str(out/(name+'-debug.log'))]
 if name.startswith('bios'):args+=['-drive','format=raw,file=graphics-g0.2-artifacts/m16-regression/media/veyos-bios.img,index=0,media=disk,snapshot=on']
 else:args+=firmware_args(name)+['-boot','order=d','-cdrom','graphics-g0.2-artifacts/m16-regression/media/veyos-uefi.iso']
 if name.endswith('-max'):args+=['-cpu','max']
 nofile='nofile' in name
 fixture='compat-native' if 'native' in name else 'compat-test'
 if not nofile:args+=['-fw_cfg',f'name=opt/veyos/compat.elf,file=userland/compat_test/{fixture}']
 if 'sata' in name:args+=['-device','ich9-ahci,id=ahci','-drive',f'id=sata0,file={disk},if=none,format=raw','-device','ide-hd,drive=sata0,bus=ahci.0']
 with (out/(name+'-stderr.log')).open('w') as err:
  p=subprocess.Popen(args,stderr=err)
  try:
   end=time.monotonic()+30
   while time.monotonic()<end:
    if log.exists() and b'[SHELL] prompt ready' in log.read_bytes():break
    if p.poll() is not None:raise RuntimeError('QEMU exited')
    time.sleep(.1)
   s=socket.socket(socket.AF_UNIX);s.settimeout(3);s.connect(str(sock));f=s.makefile('rwb');f.readline()
   def call(cmd,arg=None):
    m={'execute':cmd}
    if arg is not None:m['arguments']=arg
    f.write((json.dumps(m)+'\n').encode());f.flush()
    while True:
     line=f.readline()
     if not line:raise RuntimeError('QMP closed')
     msg=json.loads(line)
     if 'return' in msg or 'error' in msg:return msg
   call('qmp_capabilities')
   commands=['help','echo isolated','sysinfo','ps'] + ([] if nofile else ['spawn /boot/compat-test'])
   # Drain a stale firmware/QEMU key event before checking the first command.
   call('human-monitor-command',{'command-line':'sendkey backspace'});time.sleep(.25)
   def wait_prompt(count):
    until=time.monotonic()+25
    while time.monotonic()<until:
     if log.read_bytes().count(b'[SHELL] prompt ready')>=count:return
     time.sleep(.1)
    raise RuntimeError(f'shell prompt {count} timed out')
   for index,command in enumerate(commands):
    for char in command:
     key={' ':'spc','/':'slash','-':'minus','.':'dot'}.get(char,char)
     call('human-monitor-command',{'command-line':'sendkey '+key});time.sleep(.25)
    call('human-monitor-command',{'command-line':'sendkey ret'})
    wait_prompt(index+2)
   command_deadline=time.monotonic()+20
   while time.monotonic()<command_deadline:
    observed=log.read_bytes()
    input_done=all(('[SHELL] command: '+cmd).encode() in observed for cmd in commands) and observed.count(b'[SHELL] prompt ready')>=len(commands)+1
    spawned_fixture_done=nofile or (
     observed.count(b'[TEST:M15] spawn/wait/FD inheritance/pipe/fault PASS')>=3
     and observed.count(b'[TEST:M15] exec PID/argv/env/FD/CPU reset PASS')>=3
     and b'[TEST:M15] external ELF/exec/wait/accounting/root-idle PASS' in observed
    )
    if input_done and spawned_fixture_done:
     break
    time.sleep(.1)
   call('stop')
   state={'command':args,'registers':call('human-monitor-command',{'command-line':'info registers'}),'pic':call('human-monitor-command',{'command-line':'info pic'}),'status':call('query-status')}
   call('screendump',{'filename':str(out/(name+'.ppm'))})
   # Capture physical kernel table, counters and root/idle via GDB in separate test.
   text=log.read_bytes()
   state['shell_input']=all(('[SHELL] command: '+cmd).encode() in text for cmd in commands) and text.count(b'[SHELL] prompt ready')>=len(commands)+1
   state['vcl_ready']=b'[VCL] Ready' in text
   state['kernel_regression']=b'[TEST] sleep/wakeup/preemption/kernel-return/reclaim PASS' in text
   exits=re.findall(rb'\[PROC\] pid=(\d+) -> exited code=0',text)
   state['trusted_children']=b'Hello from VeyOS userland!' in text and b'[SCHED-TEST] Multi-tasking Ring 3 process active!' in text and len(exits)>=3 and all(int(pid)>1 for pid in exits)
   state['reclaim']=b'[TEST] child-exit/root-preservation/reclaim PASS' in text
   state['no_panic']=b'PANIC' not in text and b'panicked' not in text
   state['owned_copy']=b'[TEST:M13] ownership/copy/permissions/huge/isolation/reclaim PASS' in text
   state['ring3_efault']=b'[TEST:M13] Ring3 invalid syscalls PASS' in text
   state['fault_recovery']=b'[TEST:M13] fault-containment/NX/root-idle PASS' in text and text.count(b'[USER FAULT]')==(15 if nofile else 18) and text.count(b'repeated user faults recovered round=')==3
   state['hardware_protection']=b'[ISOLATION] WP=1 NX=1' in text and (not name.endswith('-max') or b'SMEP=1 SMAP=1' in text)
   state['allocator']=b'[TEST:M14] allocator alignment/fragmentation/exhaustion PASS' in text
   state['oom_rollback']=b'[TEST:M14] PMM/heap/PCB/TCB OOM rollback PASS' in text and b'[TEST:M14] partial-map rollback/VFS error locks PASS' in text
   state['loader_stack']=b'[TEST:M14] 16KiB VFS loader stack/OOM PASS' in text
   state['cpu_tls']=text.count(b'[TEST:M14] Ring3 FPU/TLS/syscall/sleep PASS')==3 and b'[TEST:M14] concurrent CPU/TLS/lifecycle baseline PASS' in text
   preempts=re.findall(rb'\[TEST:M14\] timer-frame switches=(\d+)',text)
   state['runtime_preemption']=bool(preempts) and int(preempts[-1])>0
   regs=state['registers'].get('return','')
   cr4=re.search(r'CR4=([0-9a-fA-F]+)',regs)
   state['cpu_restrictions']=b'[TEST:M14] AVX/FSGSBASE restriction fault recovery PASS' in text and bool(cr4) and int(cr4.group(1),16)&((1<<16)|(1<<18))==0
   state['fault_records']=[{'pid':int(pid),'vector':int(vec),'error_code':int(ec,16)} for pid,vec,ec in re.findall(rb'\[USER FAULT\] pid=(\d+) vector=(\d+) error=0x([0-9a-f]+)',text)]
   state['compatibility']=b'[TEST:M15] wait/adoption/shared-description/reclaim PASS' in text and text.count(b'[TEST:M15] spawn/wait/FD inheritance/pipe/fault PASS')==3 and text.count(b'[TEST:M15] exec PID/argv/env/FD/CPU reset PASS')==3 and b'[TEST:M15] external ELF/exec/wait/accounting/root-idle PASS' in text
   state['exec_oom']=b'[TEST:M15] exec OOM/failed-spawn inherited-FD rollback PASS' in text
   state['external_fixture']=not nofile
   if nofile:
    state['compatibility']=b'[TEST:M15] wait/adoption/shared-description/reclaim PASS' in text and b'[TEST:M15] external ELF SKIP (no fw_cfg file)' in text
   state['disk_before']=before;state['disk_after']=digest(disk)
   state['disk_unchanged']=state['disk_before']==state['disk_after']
   (out/(name+'-state.json')).write_text(json.dumps(state,indent=2))
   call('quit');p.wait(timeout=3)
   results.append({'name':name,'shell_input':state['shell_input'],'vcl_ready':state['vcl_ready'],'disk_unchanged':state['disk_unchanged'],'kernel_regression':state['kernel_regression'],'trusted_children':state['trusted_children'],'reclaim':state['reclaim'],'no_panic':state['no_panic'],'owned_copy':state['owned_copy'],'ring3_efault':state['ring3_efault'],'fault_recovery':state['fault_recovery'],'hardware_protection':state['hardware_protection'],**{k:state[k] for k in ['allocator','oom_rollback','loader_stack','cpu_tls','runtime_preemption','cpu_restrictions','compatibility','exec_oom'] if not nofile or k!='exec_oom'}})
   print(results[-1],flush=True)
   (out/'results.json').write_text(json.dumps(results,indent=2))
  finally:
   if p.poll() is None:p.terminate();p.wait(timeout=3)
(out/'results.json').write_text(json.dumps(results,indent=2))
if not all(all(v for k,v in r.items() if k!='name') for r in results):sys.exit(1)

#!/usr/bin/env python3
"""Bounded QMP boot/input/reboot test; only writes its own disposable image."""
import subprocess,socket,json,time,pathlib,hashlib,sys,re
root=pathlib.Path.cwd(); out=root/'milestone12-artifacts'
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
names=sys.argv[1:] or ['bios','bios-sata','uefi','uefi-sata','bios-sata-reboot','uefi-sata-reboot']
for name in names:
 sock=out/(name+'.sock');log=out/(name+'-serial.log')
 if sock.exists():sock.unlink()
 log.write_bytes(b'')
 args=['qemu-system-x86_64','-m','128M','-display','none','-serial',f'file:{log}','-qmp',f'unix:{sock},server=on,wait=off','-no-reboot','-no-shutdown','-d','guest_errors','-D',str(out/(name+'-debug.log'))]
 if name.startswith('bios'):args+=['-drive','format=raw,file=build/veyos.img,index=0,media=disk,snapshot=on']
 else:args+=['-bios','/usr/share/edk2/x64/OVMF.4m.fd','-cdrom','milestone12-artifacts/iso/veyos.iso']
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
   for key in ['h','e','l','p','ret']:
    call('human-monitor-command',{'command-line':'sendkey '+key});time.sleep(.15)
   time.sleep(2)
   call('stop')
   state={'command':args,'registers':call('human-monitor-command',{'command-line':'info registers'}),'pic':call('human-monitor-command',{'command-line':'info pic'}),'status':call('query-status')}
   call('screendump',{'filename':str(out/(name+'.ppm'))})
   # Capture physical kernel table, counters and root/idle via GDB in separate test.
   text=log.read_bytes()
   state['shell_input']=b'[SHELL] command: help' in text and text.count(b'[SHELL] prompt ready')>=2
   state['vcl_ready']=b'[VCL] Ready' in text
   state['kernel_regression']=b'[TEST] sleep/wakeup/preemption/kernel-return/reclaim PASS' in text
   exits=re.findall(rb'\[PROC\] pid=(\d+) -> exited code=0',text)
   state['trusted_children']=b'Hello from VeyOS userland!' in text and b'[SCHED-TEST] Multi-tasking Ring 3 process active!' in text and len(exits)==3 and all(int(pid)>1 for pid in exits)
   state['reclaim']=b'[TEST] child-exit/root-preservation/reclaim PASS' in text
   state['no_panic']=b'PANIC' not in text and b'panicked' not in text
   state['disk_before']=before;state['disk_after']=digest(disk)
   state['disk_unchanged']=state['disk_before']==state['disk_after']
   (out/(name+'-state.json')).write_text(json.dumps(state,indent=2))
   call('quit');p.wait(timeout=3)
   results.append({'name':name,'shell_input':state['shell_input'],'vcl_ready':state['vcl_ready'],'disk_unchanged':state['disk_unchanged'],'kernel_regression':state['kernel_regression'],'trusted_children':state['trusted_children'],'reclaim':state['reclaim'],'no_panic':state['no_panic']})
   print(results[-1],flush=True)
  finally:
   if p.poll() is None:p.terminate();p.wait(timeout=3)
(out/'results.json').write_text(json.dumps(results,indent=2))
if not all(all(v for k,v in r.items() if k!='name') for r in results):sys.exit(1)

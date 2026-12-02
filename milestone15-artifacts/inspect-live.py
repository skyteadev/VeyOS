#!/usr/bin/env python3
"""Read current identities and monotonically advancing tick/switch counters twice."""
import subprocess,time,pathlib,re,json,sys
root=pathlib.Path.cwd();out=root/'milestone15-artifacts';elf='kernel/target/x86_64-veyos/release/veyos-kernel'
nm=subprocess.check_output(['nm','-C',elf],text=True)
syms={line.split(maxsplit=2)[2]:int(line.split()[0],16) for line in nm.splitlines() if len(line.split(maxsplit=2))==3 and re.match(r'^[0-9a-f]',line)}
names=['veyos_kernel::vcl::thread::CURRENT_TID','veyos_kernel::vcl::process::CURRENT_PID','veyos_kernel::vcl::scheduler::IDLE_TID','veyos_kernel::vcl::scheduler::SWITCHES','veyos_kernel::vdba::timer::tick::GLOBAL_TICKS']
args=['qemu-system-x86_64','-drive','format=raw,file=build/veyos.img,snapshot=on','-m','128M','-display','none','-monitor','none','-serial','file:milestone15-artifacts/live-serial.log','-gdb','tcp:127.0.0.1:12345','-no-reboot','-no-shutdown']
prefix='max-' if 'max' in sys.argv else ''
if prefix:args+=['-cpu','max']
args[args.index('-serial')+1]='file:milestone15-artifacts/'+prefix+'live-serial.log'
args+=['-fw_cfg','name=opt/veyos/compat.elf,file=userland/compat_test/compat-test']
p=subprocess.Popen(args)
try:
 time.sleep(5)
 for i in range(2):
  commands=['set pagination off','target remote 127.0.0.1:12345','info registers rip rsp eflags cr3']
  for name in names:commands+=['x/gx '+hex(syms[name])]
  commands+=['x/12i $rip','detach']
  r=subprocess.run(['gdb','-q','-batch',elf]+sum([['-ex',c] for c in commands],[]),capture_output=True,text=True,timeout=10)
  (out/f'{prefix}live-{i}.log').write_text(r.stdout+r.stderr)
  print(r.stdout,flush=True)
  time.sleep(2)
 (out/(prefix+'live-symbols.json')).write_text(json.dumps({n:hex(syms[n]) for n in names},indent=2))
finally:p.terminate();p.wait(timeout=3)

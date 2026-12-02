import subprocess,time
args=['qemu-system-x86_64','-drive','format=raw,file=build/veyos.img,snapshot=on','-m','128M','-display','none','-monitor','none','-serial','file:audit-artifacts/gdb-bios-serial.log','-gdb','tcp:127.0.0.1:12345','-no-reboot','-no-shutdown']
p=subprocess.Popen(args)
try:
 time.sleep(3)
 cmds=['set pagination off','target remote 127.0.0.1:12345','info registers rip rsp eflags cr3','x/8gx 0x88788','x/140gx 0x88790','x/72gx 0x122170','x/gx 0x1223e0','x/20gx $rsp','x/8i $rip','detach']
 out=subprocess.run(['gdb','-q','-batch','kernel/target/x86_64-veyos/release/veyos-kernel']+sum([['-ex',x] for x in cmds],[]),capture_output=True,text=True,timeout=10)
 open('audit-artifacts/gdb-bios-state.log','w').write(out.stdout+out.stderr)
 print(out.stdout[-2300:])
finally:p.terminate();p.wait(timeout=3)

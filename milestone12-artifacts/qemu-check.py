import subprocess,socket,json,time,pathlib
root=pathlib.Path.cwd()
for name,extra in [('bios',[]),('bios-sata',['-device','ich9-ahci,id=ahci','-drive','id=sata0,file=milestone12-artifacts/sata.img,if=none,format=raw,snapshot=on','-device','ide-hd,drive=sata0,bus=ahci.0']),('uefi',['-bios','/usr/share/edk2/x64/OVMF.4m.fd','-cdrom','milestone12-artifacts/iso/veyos.iso']),('uefi-sata',['-bios','/usr/share/edk2/x64/OVMF.4m.fd','-cdrom','milestone12-artifacts/iso/veyos.iso','-device','ich9-ahci,id=ahci','-drive','id=sata0,file=milestone12-artifacts/sata.img,if=none,format=raw,snapshot=on','-device','ide-hd,drive=sata0,bus=ahci.0'])]:
    if name != 'bios': continue
    if name=='bios-sata': subprocess.run(['qemu-img','create','-f','raw','milestone12-artifacts/sata.img','64M'],check=True)
    sock=str(root/'milestone12-artifacts'/f'{name}.sock')
    args=['qemu-system-x86_64','-m','128M','-display','none','-serial',f'file:milestone12-artifacts/{name}-serial.log','-qmp',f'unix:{sock},server=on,wait=off','-no-reboot','-no-shutdown','-d','guest_errors','-D',f'milestone12-artifacts/{name}-debug.log']
    if name.startswith('bios'): args+=['-drive','format=raw,file=build/veyos.img,index=0,media=disk,snapshot=on']
    args+=extra
    with open(f'milestone12-artifacts/{name}-stderr.log','w') as err:
        p=subprocess.Popen(args,stderr=err)
        try:
            time.sleep(10)
            s=socket.socket(socket.AF_UNIX);s.settimeout(3);s.connect(sock);f=s.makefile('rwb');f.readline()
            def call(cmd,arg=None):
                msg={'execute':cmd}
                if arg is not None:msg['arguments']=arg
                f.write((json.dumps(msg)+'\n').encode());f.flush()
                while True:
                    r=json.loads(f.readline())
                    if 'return' in r or 'error' in r:return r
            call('qmp_capabilities');call('stop')
            out={'command':args,'status':call('query-status'),'registers':call('human-monitor-command',{'command-line':'info registers'}),'pic':call('human-monitor-command',{'command-line':'info pic'})}
            call('screendump',{'filename':str(root/'milestone12-artifacts'/f'{name}.ppm')})
            pathlib.Path(f'milestone12-artifacts/{name}-state.json').write_text(json.dumps(out,indent=2))
            call('quit');p.wait(timeout=3)
            print(name,out['registers'])
        finally:
            if p.poll() is None:p.terminate();p.wait(timeout=3)

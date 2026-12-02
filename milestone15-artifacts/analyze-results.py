#!/usr/bin/env python3
"""Corroborate boot markers with fault records, accounting, CPU state and image hashes."""
import json,re,pathlib,hashlib,subprocess
out=pathlib.Path('milestone15-artifacts');rows=json.loads((out/'results.json').read_text());assert len(rows)==16
report={'configurations':{},'additional_checks':{},'skipped':{},'historical_failures':[]}
for row in rows:
 name=row['name'];state=json.loads((out/(name+'-state.json')).read_text());text=(out/(name+'-serial.log')).read_text()
 regs=state['registers']['return'];cr0=int(re.search(r'CR0=([0-9a-fA-F]+)',regs)[1],16);cr4=int(re.search(r'CR4=([0-9a-fA-F]+)',regs)[1],16)
 external=state['external_fixture'];extra=3 if external else 0
 records=state['fault_records'];checks={k:bool(v) for k,v in row.items() if k!='name'}
 checks.update(fault_vectors=[r['vector'] for r in records]==[14,14,14,13]*3+[14,6,6]+[6]*extra,
   fault_errors=[r['error_code'] for r in records]==[5,4,7,0]*3+[21,0,0]+[0]*extra,
   protected_registers=bool(cr0&((1<<16)|(1<<1)|(1<<5))==((1<<16)|(1<<1)|(1<<5)) and not cr0&((1<<2)|(1<<3)) and cr4&((1<<9)|(1<<10))==((1<<9)|(1<<10)) and not cr4&((1<<16)|(1<<17)|(1<<18))),
   max_smep_smap=not name.endswith('-max') or cr4&((1<<20)|(1<<21))==((1<<20)|(1<<21)),
   child_fault_ids=all(r['pid']>1 for r in records),
   parser_rejection='[TEST:M15] ELF/PE rejection/ABI boundaries PASS' in text)
 samples={}
 for milestone in (14,15) if external else (14,):
  pattern=rf'\[TEST:M{milestone}\] {{}} frames=(\d+) heap-used=(\d+) processes=(\d+)'
  base=re.search(pattern.format('baseline'),text);final=re.search(pattern.format('final'),text)
  checks[f'M{milestone}_accounting']=bool(base and final and base.groups()==final.groups())
  samples[f'M{milestone}']={'baseline':list(map(int,base.groups())) if base else None,'final':list(map(int,final.groups())) if final else None}
 if external:
  checks['real_waited_statuses']=len(re.findall(r'-> exited code=37',text))==24
  checks['exec_success_same_pid']=text.count('[TEST:M15] exec PID/argv/env/FD/CPU reset PASS')==3
 statuses={k:'PASS' if v else 'FAIL' for k,v in checks.items()}
 if not external:statuses.update(external_ELF='SKIP',exec_OOM='SKIP')
 report['configurations'][name]={'checks':statuses,'accounting':samples,'CR0':hex(cr0),'CR4':hex(cr4),'fault_records':records,'disk_before':state['disk_before'],'disk_after':state['disk_after']}
elf=pathlib.Path('kernel/target/x86_64-veyos/release/veyos-kernel');flat=pathlib.Path('build/kernel.bin');image=pathlib.Path('build/veyos.img')
report['additional_checks']['ISO_matches_ELF']='PASS' if elf.read_bytes()==(out/'iso/root/kernel.elf').read_bytes() else 'FAIL'
report['flat_bytes']=flat.stat().st_size;report['additional_checks']['BIOS_budget']='PASS' if flat.stat().st_size<=589824 else 'FAIL'
disasm=subprocess.check_output(['objdump','-d',str(elf)],text=True);(out/'kernel-disassembly.txt').write_text(disasm)
report['additional_checks']['soft_float_kernel']='PASS' if not re.search(r'\b[xyz]mm\d+',disasm) else 'FAIL'
report['additional_checks']['TLS_free_kernel']='PASS' if not re.search(r'%(?:fs|gs):',disasm) else 'FAIL'
for prefix in ('','max-'):
 values=[]
 for i in range(2):
  text=(out/f'{prefix}live-{i}.log').read_text();values.append([int(v,16) for v in re.findall(r'>:\s*0x([0-9a-f]+)',text)])
 good=all(v[:3]==[1,1,2] for v in values) and values[1][-1]>values[0][-1] and values[1][-2]>=values[0][-2]
 report['additional_checks'][prefix+'live_root_idle_timer']='PASS' if good else 'FAIL'
 report[prefix+'live_counters']=values
report['historical_failures']=[{'status':'FAIL (resolved)','evidence':'initial-exec-leak-serial.log','cause':'successful exec abandoned argv/env Vec values before Drop; split prepare and commit'}, {'status':'FAIL (resolved)','evidence':'initial-harness-failure.log','cause':'a harness edit created a tuple key; corrected'}, {'status':'FAIL (resolved)','evidence':'chdir-build-failure.log','cause':'CWD normalizer requires 256-byte scratch; corrected and capped PCB CWD at 128'}]
report['skipped']={k:'SKIP: '+v for k,v in {
 'fork_clone':'not implemented; ENOSYS rather than simulated POSIX fork',
 'dynamic_linking_glibc':'PT_INTERP/PT_DYNAMIC/PT_TLS/ET_DYN are rejected',
 'Windows_WLink_WinL_packages':'ABI/parser boundaries only; no execution or installation',
 'signals_wait_groups_rusage':'only final exit/fault status, wait specific/-1 and WNOHANG',
 'nonblocking_cloexec_fcntl':'not implemented; unsupported flags rejected',
 'formatted_SATA_IO_power_loss':'sentinel raw data preservation tested; formatted VDFS persistence not certified',
 'SMP_real_hardware_long_soak':'BSP QEMU and bounded runs only',
 'console_blocking_input':'console read still polls and can report zero when no key is ready',
 'automatic_ELF_TLS_AVX':'unsupported; FS/GS explicit setter and FXSAVE runtime only',
 'whole_kernel_UEFI_OOM':'selected deterministic PMM/heap/image/stack/process/thread failure paths only',
}.items()}
low=json.loads((out/'low-memory-result.json').read_text())
report['additional_checks']['low_memory_fail_fast']='PASS' if low['status']=='PASS' and low['boot_image_sha256']==hashlib.sha256(image.read_bytes()).hexdigest() else 'FAIL'
manifest={str(p):hashlib.sha256(p.read_bytes()).hexdigest() for p in [elf,flat,image,out/'iso/veyos.iso',pathlib.Path('userland/compat_test/compat-test'),pathlib.Path('userland/compat_test/compat-native')]}
(out/'final-manifest.json').write_text(json.dumps(manifest,indent=2)+'\n');(out/'verification.json').write_text(json.dumps(report,indent=2)+'\n')
failures=[name+':'+key for name,r in report['configurations'].items() for key,v in r['checks'].items() if v=='FAIL']+[key for key,v in report['additional_checks'].items() if v=='FAIL']
print(json.dumps({'configurations':len(rows),'FAIL':failures,'flat_bytes':report['flat_bytes']},indent=2));assert not failures

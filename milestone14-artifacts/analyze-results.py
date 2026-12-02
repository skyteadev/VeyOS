#!/usr/bin/env python3
"""Validate matrix evidence beyond PASS text; no guest or disk writes."""
import json,re,pathlib,sys,hashlib,subprocess
out=pathlib.Path('milestone14-artifacts')
rows=json.loads((out/'results.json').read_text())
assert len(rows)==10, 'incomplete matrix'
expected_vectors=[14,14,14,13]*3+[14,6,6]
expected_errors=[5,4,7,0]*3+[21,0,0]
report={'configurations':{},'additional_checks':{},'limitations':{}}
for row in rows:
 name=row['name']; state=json.loads((out/(name+'-state.json')).read_text());text=(out/(name+'-serial.log')).read_text()
 regs=state['registers']['return']
 cr0=int(re.search(r'CR0=([0-9a-fA-F]+)',regs)[1],16)
 cr4=int(re.search(r'CR4=([0-9a-fA-F]+)',regs)[1],16)
 baseline=re.search(r'\[TEST:M14\] baseline frames=(\d+) heap-used=(\d+) processes=(\d+)',text)
 final=re.search(r'\[TEST:M14\] final frames=(\d+) heap-used=(\d+) processes=(\d+)',text)
 records=state['fault_records']
 preempts=int(re.search(r'timer-frame switches=(\d+)',text)[1])
 pmm_failed=int(re.search(r'PMM injected failures=(\d+)/40',text)[1])
 heap_failed=int(re.search(r'heap injected failures=(\d+)/12',text)[1])
 checks={k:bool(v) for k,v in row.items() if k!='name'}
 checks.update(fault_vectors=[r['vector'] for r in records]==expected_vectors,
   fault_errors=[r['error_code'] for r in records]==expected_errors,
   accounting=bool(baseline and final and baseline.groups()==final.groups()),
   feature_registers=bool(cr0&(1<<16) and cr0&(1<<1) and cr0&(1<<5) and not cr0&((1<<2)|(1<<3)) and cr4&((1<<9)|(1<<10))==((1<<9)|(1<<10)) and not cr4&((1<<16)|(1<<17)|(1<<18))),
   smep_smap=not name.endswith('-max') or cr4&((1<<20)|(1<<21))==((1<<20)|(1<<21)),
   bounded_failure_coverage=20<pmm_failed<40 and 0<heap_failed<12,
   identities=all(r['pid']>1 for r in records))
 report['configurations'][name]={'checks':{k:'PASS' if v else 'FAIL' for k,v in checks.items()},'CR0':hex(cr0),'CR4':hex(cr4),
   'baseline':list(map(int,baseline.groups())) if baseline else None,'final':list(map(int,final.groups())) if final else None,
   'timer_frame_switches':preempts,'pmm_failed_budgets':pmm_failed,'heap_failed_budgets':heap_failed,
   'disk_before':state['disk_before'],'disk_after':state['disk_after'],'fault_records':records}
elf=pathlib.Path('kernel/target/x86_64-veyos/release/veyos-kernel')
isoelf=out/'iso/root/kernel.elf'
report['additional_checks']['ISO_kernel_matches_tested_ELF']='PASS' if elf.read_bytes()==isoelf.read_bytes() else 'FAIL'
size=pathlib.Path('build/kernel.bin').stat().st_size
report['kernel_flat_bytes']=size
report['additional_checks']['BIOS_loader_budget']='PASS' if size<=589824 else 'FAIL'
disasm=subprocess.check_output(['objdump','-d',str(elf)],text=True)
(out/'kernel-disassembly.txt').write_text(disasm)
report['additional_checks']['kernel_has_no_XMM_YMM_ZMM_operands']='PASS' if not re.search(r'\b[xyz]mm\d+',disasm) else 'FAIL'
report['additional_checks']['kernel_has_no_FS_GS_relative_operands']='PASS' if not re.search(r'%(?:fs|gs):',disasm) else 'FAIL'
low=(out/'low-memory-serial.log').read_text()
low_result=json.loads((out/'low-memory-result.json').read_text())
report['additional_checks']['bootstrap_heap_reservation_fail_fast']='PASS' if low_result['status']=='PASS' and low_result['boot_image_sha256']==hashlib.sha256(pathlib.Path('build/veyos.img').read_bytes()).hexdigest() and 'heap: cannot reserve contiguous 4 MiB bootstrap heap' in low and '[VCL] Ready' not in low else 'FAIL'
report['live_samples']={}
for prefix in ['', 'max-']:
 samples=[]
 for i in range(2):
  t=(out/f'{prefix}live-{i}.log').read_text()
  values=[int(x,16) for x in re.findall(r'>:\s*0x([0-9a-f]+)',t)]
  rsp=int(re.search(r'^rsp\s+0x([0-9a-f]+)',t,re.M)[1],16)
  cr3=int(re.search(r'^cr3\s+0x([0-9a-f]+)',t,re.M)[1],16)
  flags=int(re.search(r'^eflags\s+0x([0-9a-f]+)',t,re.M)[1],16)
  samples.append({'identities_switches_ticks':values,'RSP':hex(rsp),'CR3':hex(cr3),'RFLAGS':hex(flags)})
 valid=all(x['identities_switches_ticks'][:3]==[1,1,2] and 0x4f0000<=int(x['RSP'],16)<0x500000 and int(x['CR3'],16)==0x200000 for x in samples) and samples[1]['identities_switches_ticks'][-1]>samples[0]['identities_switches_ticks'][-1]
 report['live_samples'][prefix or 'default']=samples
 report['additional_checks'][('max' if prefix else 'default')+'_live_root_idle_stack_timer']='PASS' if valid else 'FAIL'
for key,why in {
 'XSAVE_AVX':'SKIP: deliberately unsupported; OSXSAVE disabled and AVX #UD containment tested',
 'dedicated_MMX_workload':'SKIP: FXSAVE covers aliased x87/MMX registers; separate MMX instructions not exercised',
 'real_hardware_SMP':'SKIP: BSP QEMU only; no remote TLB/page pinning protocol',
 'extended_soak':'SKIP: bounded boot, fault and lifecycle loops only',
 'whole_kernel_OOM':'SKIP: deterministic PMM/heap/map/image/stack/PCB/TCB paths tested, not every driver/UEFI allocation',
 'formatted_filesystem_power_loss':'SKIP: raw sentinel preservation only',
}.items():report['limitations'][key]=why
(out/'runtime-results.json').write_text(json.dumps(report,indent=2)+'\n')
failed=[f'{name}:{k}' for name,r in report['configurations'].items() for k,v in r['checks'].items() if v=='FAIL']
failed += [k for k,v in report['additional_checks'].items() if v=='FAIL']
print(json.dumps({'configurations':len(rows),'failed':failed,'flat_bytes':size},indent=2))
if failed:sys.exit(1)

#!/usr/bin/env python3
"""Expected bootstrap failure on disposable snapshot media, bounded to six seconds."""
import subprocess,pathlib,json,hashlib,sys
out=pathlib.Path('milestone14-artifacts')
args=['timeout','6','qemu-system-x86_64','-m','8M','-drive','format=raw,file=build/veyos.img,snapshot=on','-display','none','-monitor','none','-serial',f'file:{out}/low-memory-serial.log','-no-reboot','-no-shutdown']
with (out/'low-memory-stderr.log').open('w') as err:
 r=subprocess.run(args,stderr=err,stdout=err,timeout=10)
text=(out/'low-memory-serial.log').read_text()
passed=r.returncode==124 and 'heap: cannot reserve contiguous 4 MiB bootstrap heap' in text and '[VCL] Ready' not in text
result={'status':'PASS' if passed else 'FAIL','meaning':'explicit bootstrap heap failure, not boot success','exit_code':r.returncode,'command':args,'boot_image_sha256':hashlib.sha256(pathlib.Path('build/veyos.img').read_bytes()).hexdigest()}
(out/'low-memory-result.json').write_text(json.dumps(result,indent=2)+'\n')
print(result['status'])
if not passed:sys.exit(1)

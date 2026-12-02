#!/usr/bin/env bash
set -euo pipefail
out=milestone19.2-a1-artifacts/host
mkdir -p "$out"
run_rs() {
  local source="$1" name="$2" timeout_sec="${3:-120}"
  rustc --edition=2021 --test "$source" -o "$out/$name"
  timeout "$timeout_sec" "$out/$name" --test-threads=1 > "$out/$name.log" 2>&1
}
PYTHONPATH=tools python3 -m unittest tools/test_bios_loader.py -v > "$out/bios-loader.log" 2>&1
rustc --edition=2021 --test -C opt-level=2 tools/vdfs_host_tests.rs \
  -o "$out/vdfs-host-tests" 2> "$out/vdfs-compile.log"
# VDFS image/crash-boundary tests construct large deterministic test data and
# need a larger host thread stack than the kernel's normal test invocation.
RUST_MIN_STACK=16777216 timeout 120 "$out/vdfs-host-tests" --test-threads=1 --nocapture > "$out/vdfs-host-tests.log" 2>&1
python3 -m unittest tools/test_vdfs_check.py -v > "$out/vdfs-checker.log" 2>&1
run_rs tools/vcl_cpu_local_host_tests.rs vcl-cpu-local 120
run_rs tools/smp_queue_host_tests.rs smp-queue 120
run_rs tools/madt_host_tests.rs madt 120
run_rs tools/rsdp_host_tests.rs rsdp 120
run_rs tools/smp_layout_host_tests.rs smp-layout 120
printf 'All M19.2-A.1 host suites passed; logs: %s/*.log\n' "$out"

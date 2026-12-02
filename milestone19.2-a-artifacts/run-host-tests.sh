#!/usr/bin/env bash
set -euo pipefail
out=milestone19.2-a-artifacts/host
mkdir -p "$out"
run_rust_test() {
  local source="$1" name="$2"
  rustc --edition=2021 --test "$source" -o "/tmp/$name"
  timeout 120 "/tmp/$name" --test-threads=1 > "$out/$name.log" 2>&1
}
run_rust_test tools/vcl_cpu_local_host_tests.rs m19_2a_cpu_local
run_rust_test tools/smp_queue_host_tests.rs m19_2a_smp_queue
run_rust_test tools/madt_host_tests.rs m19_2a_madt
run_rust_test tools/rsdp_host_tests.rs m19_2a_rsdp
run_rust_test tools/smp_layout_host_tests.rs m19_2a_trampoline_layout
rustc --edition=2021 --test -C opt-level=2 tools/vdfs_host_tests.rs -o /tmp/m19_2a_vdfs
RUST_MIN_STACK=16777216 timeout 120 /tmp/m19_2a_vdfs --test-threads=1 > "$out/m19_2a_vdfs.log" 2>&1
timeout 60 python3 -m unittest tools/test_vdfs_check.py -v > "$out/m19_2a_checker.log" 2>&1
echo "M19.2-A host checks completed; see $out/*.log"

# Testing VeyOS

## Result vocabulary

- **PASS:** command executed and the named assertions passed with retained evidence.
- **FAIL:** executed and an assertion/command failed. Keep its original logs even if an isolated rerun succeeds.
- **SKIP:** a test exists but could not be run; include the concrete reason.
- **NOT VERIFIED:** required evidence/test support does not exist or the environment cannot establish the claim (for example bare-metal USB input).

Do not combine these categories into a single green count.

## Host suites

```sh
make m17-host-tests
make m18-host-tests
make m19-host-tests
make m19.1-host-tests
make m19.2-a1-full-host-tests
python3 -m unittest tools/test_vdfs_check.py -v
rustc --edition=2021 --test kernel/src/terminal/scrollback.rs -o /tmp/veyos-scrollback && /tmp/veyos-scrollback
rustc --edition=2021 --test kernel/src/graphics/raster.rs -o /tmp/veyos-raster && /tmp/veyos-raster
rustc --edition=2021 --test kernel/src/terminal/ansi.rs -o /tmp/veyos-ansi && /tmp/veyos-ansi
rustc --edition=2021 --test kernel/src/graphics/virtio/protocol.rs -o /tmp/veyos-gpu-protocol && timeout 30 /tmp/veyos-gpu-protocol
```

Some historical helper scripts additionally expect generated images from earlier persistence tests. Run the relevant diagnostic/persistence target first; never substitute a missing fixture with a fabricated PASS.

## QEMU smoke and regression

Portable CI uses QEMU TCG with explicit `-accel tcg,thread=multi`. OVMF and QEMU x86_64 must be installed.

```sh
make m19.2-a1-build
VEYOS_QEMU_ACCELS='tcg,thread=multi' VEYOS_QEMU_CPUS=1 python3 milestone19.2-a1-artifacts/boot_matrix.py
timeout 900 python3 graphics-g0.2-artifacts/smoke.py --smp-matrix
timeout 900 make m19.2-a1-m16-regression
timeout 900 make m19.2-a1-smp-regressions
timeout 300 make m18-qemu-crash-replay
timeout 600 make g31-qemu-test
```

The full hosted regression workflow runs independent suite shards and uploads each JSON result, serial log, and diagnostic report. Optional KVM cases execute only when the runner can open `/dev/kvm`; otherwise the job records **SKIP**. QEMU `sendkey` can use emulated PS/2 input, so xHCI enumeration in the G0.2 suite does not prove USB-only keyboard input.

## Storage and hardware safety

Persistence/crash tests create disposable files under milestone artifact directories. The M16+ QEMU disk-format diagnostic additionally creates its exact `fw_cfg` capability token exclusively in that ignored artifact directory; it refuses to overwrite a token with unexpected contents. Test scripts must refuse to overwrite existing disk images and must not use physical block devices. SATA sentinel tests compare hashes; writable persistence uses a separate disposable image. Never run `make flash` as a test.

HP 240 G8, VMware Workstation, USB-only keyboard input, non-QEMU devices, and real power-loss behavior are not claimed by QEMU results. See [hardware validation](HARDWARE_COMPATIBILITY.md).

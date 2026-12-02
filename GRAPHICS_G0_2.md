# VeyOS Graphics G0.2 — USB Keyboard, Framebuffer Performance, and Scrollback

## Status

Implementation is built and verified in bounded QEMU runs. QEMU emulation is not physical HP 240 G8 or VMware validation.

## Architecture findings and fixes

The repository had two xHCI control paths. The canonical VDBA path owns command/event rings, slots, descriptors and HID polling. The legacy `kernel/src/drivers/xhci.rs` path contained initialization and keyboard code of its own. Contrary to the previous assumption, `drivers::init()` called `xhci::inspect()`, and that function performed BIOS ownership handoff, controller bring-up, port power and connected-port resets before VDBA initialization. A later legacy keyboard fallback could reset the same controller again. This was a real lifecycle conflict.

The legacy inspection path now reads state only. Legacy reset/keyboard-start compatibility entrypoints no longer mutate the controller; VDBA is the sole runtime owner. `usb scan` reports live VDBA port and enumeration state and is read-only. Runtime USB reset remains intentionally disabled until coordinated slot/ring teardown exists.

VDBA scans the complete `MaxPorts` range reported by xHCI (the register is 8 bits), rather than stopping at 16 ports. Before reading port registers it validates BAR0 as MMIO, uses its reported size without silently extending it, checks address arithmetic, and verifies the full port-register range and command/operational offsets. Command completion events are matched to the submitted command TRB pointer. Enable Slot diagnostics include port and completion code. USB initialization errors are logged instead of discarded.

Enumeration remains descriptor-driven: it selects a boot HID keyboard interface when present, chooses endpoints belonging to the selected interface, configures the HID boot protocol, and records the actual discovered port. The keyboard event path preserves modifiers and navigation key identity. Existing PS/2 input is retained. Existing VDBA mouse boot-report parsing and event queue are retained; G0.2 does not add a graphical mouse cursor or desktop UI.

The earlier HP report `port=10, slot=0, cc=0` came from the legacy driver. The source does not encode port 2 as a special case. It is not possible to conclude from that message alone that port 10 was the external keyboard; it could have been another connected device, while the separate controller initialization could also have invalidated VDBA state. QEMU exposes eight ports in the tested configuration. No HP machine was attached, so the reported bare-metal failure remains **NOT VERIFIED**.

## Framebuffer and console

UEFI GOP shadow allocation now permits up to 4 MiB, subject to free-heap headroom and fallible allocation. This admits the tested 1280×720×4 = 3,686,400 byte surface. The shadow remains RAM-backed and only dirty bounds are copied to the UC framebuffer mapping. If there is insufficient heap or allocation fails, direct framebuffer access remains available. BIOS continues using its VGA text fallback.

Console `write_string` batches cursor and glyph changes before presentation, avoiding a presentation per glyph. Scrollback is a fixed-capacity 128×160 packed-cell ring in static memory. PgUp/PgDn change the visible history anchor, End returns to live output, and new output does not force the view to the bottom. Navigation redraw is full-viewport; normal character output remains dirty-region based. ANSI parsing, wrapping, tab, newline, carriage return and backspace behavior continue through the existing console/input paths.

The 8 KiB serial history ring backs `dmesg` (the command displays up to 2 KiB). Serial writes are serialized as whole byte slices to prevent AP/BSP byte-level interleaving. A finite startup-input drain removes queued firmware/driver key events before the shell prompt; QEMU otherwise presented a stale `A` at the first prompt and the old regression harness recorded `Ahelp`. The drain and recurring USB/PS/2 poll are bounded. `dmesg` can produce more console output than fits the screen; scrollback retains it.

`gfxinfo` reports framebuffer base, mode, pitch, RGBX/BGRX and the page-table mapping policy. Framebuffer mappings use the existing PCD/PWT policy; this milestone does not program PAT/MTRR or enable write-combining. `gfxbench` reports five dirty-region samples and one full-frame sample using the initialized VDBA `now_us` timer. A VirtIO-GPU dirty update measures enqueue/present behavior and is not a device-completion latency benchmark.

## Diagnostics

- `kbdstat`: VDBA keyboard readiness and discovered port.
- `usb scan`: current controller port connectivity and enumerated device state; no reset.
- `gfxinfo`: active display dimensions, pitch, format, mapping and shadow/direct mode.
- `gfxbench`: bounded dirty and full-frame presentation timings.
- `dmesg`: bounded serial-log snapshot.

## Verification

Commands:

```sh
make
make iso
rustc --edition=2021 --test kernel/src/terminal/scrollback.rs -o /tmp/veyos-g02-scrollback-tests
/tmp/veyos-g02-scrollback-tests
rustc --edition=2021 --test kernel/src/graphics/raster.rs -o /tmp/veyos-g02-raster-tests
/tmp/veyos-g02-raster-tests
rustc --edition=2021 --test kernel/src/terminal/ansi.rs -o /tmp/veyos-g02-ansi-tests
/tmp/veyos-g02-ansi-tests
timeout 900 python3 graphics-g0.2-artifacts/smoke.py --smp-matrix --kvm
timeout 300 python3 graphics-g0.2-artifacts/m16-regression/verify-regression.py uefi-max bios-sata-max
```

`make g02-qemu-test` builds the normal BIOS image and UEFI ISO, then runs the same bounded QEMU matrix. The QEMU test command is captured in each per-case JSON record. SATA-enabled regression uses only `graphics-g0.2-artifacts/m16-regression/disposable-sata.img`, created by the runner; its before/after SHA-256 is recorded in the corresponding state file.

The final G0.2 QEMU smoke matrix passed 12/12: BIOS and UEFI with xHCI and no-xHCI under TCG/1 CPU; BIOS and UEFI with xHCI under KVM/1 CPU; BIOS and UEFI with xHCI under TCG/2 and 4 CPUs; and BIOS and UEFI with xHCI under KVM/4 CPUs. All xHCI cases detected the QEMU controller (8 root ports) and enumerated the virtual USB keyboard; fallback cases booted to the shell without xHCI. Serial logs, QMP commands/register snapshots and screenshots are recorded per case. The UEFI image selected 1280×720 BGRX at 1280-pixel pitch. BIOS used 720×400 VGA text mode. PNG screenshots are provided alongside raw QMP PPM captures in `graphics-g0.2-artifacts/screenshots/`.

The fresh full M12–M16 matrix command was `timeout 900 python3 graphics-g0.2-artifacts/m16-regression/verify-regression.py`. It returned 15 clean configurations and one strict marker-count failure (`uefi-max`). The configuration was rerun with `timeout 180 python3 graphics-g0.2-artifacts/m16-regression/verify-regression.py uefi-max` and passed all checks. The first-run results are kept in `m16-regression/full-matrix-initial-results.json`; isolated rerun evidence has the `uefi-max-rerun-*` prefix. This distinction is intentional: the initial run did fail its harness assertion, and the rerun is evidence for that case rather than a rewrite of the initial result.

The dirty-region benchmark observed on a QEMU UEFI 1280×720 GOP shadow was 3,072 bytes over five samples; means were 53–217 µs across the final TCG/KVM and CPU configurations, with ranges of 15–781 µs. The single full-frame sample transferred 3,686,400 bytes and measured 8.6–33.8 ms. These guest timer observations vary with virtualized host scheduling and are not physical framebuffer throughput or FPS measurements. BIOS VGA reports no framebuffer benchmark because no linear framebuffer exists. Full per-case values are in `graphics-g0.2-artifacts/benchmarks.json`.

The earlier `uefi-max` and `bios-sata-max` failures caused by stale startup input (`Ahelp`) were resolved by a bounded keyboard-event drain; isolated reruns recorded a clean `help`. In the fresh 16-configuration matrix, 15 cases passed all checks on the first run. `uefi-max` initially failed only the harness's exact count of three M14 TLS markers. Its serial log shows two concurrently running test tasks interleaving output: the expected marker is split across writes, while both tasks exit with status 0 and the concurrent CPU/TLS lifecycle marker is present. The isolated rerun passed all assertions including the marker count. The initial result and rerun evidence are both retained; the harness was not weakened. Across the matrix, the disposable SATA sentinel SHA-256 remained `e4a086fd9edf1890b075a67fa583b1c5f029fa6366e311529392acaafa91f748`.

Final classifications: build checks **3 PASS**; focused host tests **39 PASS** (scrollback 3, raster 7, ANSI 4, VDFS 19, checker 6); G0.2 QEMU smoke **12 PASS**; M12–M16 matrix **15 PASS + 1 initial harness-marker FAIL**, followed by **1 PASS** isolated rerun. All 16 configurations therefore have a passing final verification, with the transient first-run failure preserved. USB-only key injection, physical keyboard/mouse operation, VMware, and the USB completion timeout mock are **NOT VERIFIED/SKIP** as detailed below.

## Result boundaries and limitations

QEMU verified controller discovery, root-port scanning, boot HID keyboard enumeration, shell commands, BIOS VGA fallback and UEFI GOP operation. The shell QMP smoke uses QEMU's generic `sendkey` path; it does not isolate input delivery to the emulated USB device from the emulated PS/2 keyboard. Therefore USB keyboard *enumeration* is verified, while exclusive USB HID keystroke delivery is **NOT VERIFIED**. HP 240 G8 and VMware are **NOT VERIFIED**. USB mouse hardware enumeration/report flow is not exercised in this test matrix. xHCI hotplug/re-enumeration and runtime reset are not implemented here.

There is no independent kernel profile of per-glyph flush cost before/after this change; `gfxbench` is the available presentation-path measurement. Write combining is not enabled. The 4 MiB shadow cap is a bounded policy, not a guarantee on low-memory systems. The fixed scrollback ring stores ASCII bytes and VGA-compatible color only; unsupported Unicode remains outside this renderer.

Manual hardware validation: boot UEFI on the HP 240 G8 with an external USB HID keyboard connected before power-on and then hot-plugged; record `kbdstat`, `usb scan`, port transitions, key event behavior and serial log. Repeat on VMware Workstation 26H1 with GOP enabled, then disable/withhold the emulated xHCI device to verify shell fallback. Compare actual firmware/device inventory; do not use the QEMU eight-port count as an expectation for either platform.

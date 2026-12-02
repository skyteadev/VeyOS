# VeyOS Graphics G0.1 — Framebuffer Console Polish

Date: 2026-10-25
Branch: `feat/g0-framebuffer`

## Implementation

G0.1 keeps the existing GOP/VGA boot split and shell-facing `Vga` API, while exposing the console type as `RecoveryTty` for future terminal consumers.

- Framebuffer glyphs now use a readable **12×24** bitmap rendering derived from the embedded 8×8 ASCII font. Text cells have configurable padding, cell width, character spacing, line height and header height through `ConsoleStyle`.
- The UEFI header displays **VEYOS**, version, `x86_64`, and `UEFI GOP` mode. The screen uses a dark navy background, sky-blue accents and light text.
- Cursor underline state saves/restores the pixels underneath it. Cursor movement, output, backspace, clear and cell redraw update only affected cells/pixels. BIOS VGA fallback positions the hardware text cursor through the CRT controller. Clear redraws the header; scroll copies only the text viewport so the header stays fixed.
- A fixed-size, allocation-free ANSI parser handles split/incomplete input, discards malformed/private sequences safely, and supports SGR reset, bold, inverse, the standard 16 foreground/background color codes, cursor movement (`A`–`D`, `H`/`f`), and line/screen erase (`K`, `J`). The ANSI palette maps to the existing VGA attribute ordering so BIOS colors remain correct.
- Console mutations use a global atomic try-lock with local interrupts masked during each bounded operation. The lock never waits recursively: if a fault/NMI path re-enters while held, it skips framebuffer rendering and serial diagnostics remain available. There are no heap allocations in text output or the interrupt diagnostic path.
- Existing serial output remains independent. Kernel initialization status is visible in the graphical boot viewport; the full `serial_write` stream remains available on COM1 and is not recursively routed back through the graphics console.

No VDFS structures, boot protocol, GOP mode-selection policy, or BIOS boot mode were changed. BIOS has no VBE setup/handoff and continues to use its 80×25 VGA text fallback.

## Files changed

- `kernel/src/vga.rs` — larger font, style/layout, header, cursor, ANSI actions and guarded console writes.
- `kernel/src/terminal/ansi.rs` — bounded allocation-free ANSI parser and host tests.
- `kernel/src/terminal/mod.rs` — terminal module boundary.
- `kernel/src/graphics/mod.rs` — viewport scrolling and direct/shadow scroll self-test.
- `kernel/src/main.rs` — exposes the terminal and console modules for reuse.
- `graphics-g0.1-artifacts/` — isolated build scripts, QEMU logs, states, regression evidence and screenshots. G0 evidence remains untouched under `graphics-g0-artifacts/`.
- `VEYOS_AUDIT.md` — G0.1 status and updated G0 limitations.

## Verification

Run from the repository root:

```sh
timeout 120 make
timeout 120 make uefi drivers
bash graphics-g0.1-artifacts/build-iso.sh
rustc --edition=2021 --test kernel/src/graphics/raster.rs \
  -o /tmp/veyos-g01-raster-tests
/tmp/veyos-g01-raster-tests
rustc --edition=2021 --test kernel/src/terminal/ansi.rs \
  -o /tmp/veyos-g01-ansi-tests
/tmp/veyos-g01-ansi-tests
timeout 120 python3 graphics-g0.1-artifacts/smoke.py
timeout 600 python3 graphics-g0.1-artifacts/verify-regression.py
```

The ISO builder only writes under `graphics-g0.1-artifacts/iso/`. The BIOS smoke uses `build/veyos.img` with QEMU snapshot mode; SATA regression uses only `graphics-g0.1-artifacts/disposable-sata.img`. No physical disks, destructive cleanup, or flash target were used.

### Results

- BIOS kernel build: PASS.
- UEFI loader and driver targets: PASS.
- UEFI ISO build: PASS. xorriso emitted its existing large-ESP El Torito load-size warning; OVMF booted the image.
- Raster host tests: **7/7 PASS**.
- ANSI parser host tests: **4/4 PASS**, including split/incomplete sequences, malformed/private CSI and parameter overflow recovery.
- BIOS VGA and UEFI GOP QEMU smoke: PASS. Both reached the prompt and accepted `help`, `echo`, backspace, tab and `clear`; no panic was logged. The BIOS CRT cursor and GOP underline cursor are visible in screenshots. The help output scrolled in the retained viewport capture.
- Runtime graphics tests on both firmware paths: PASS. Serial markers report padded pitch/clipping/shadow/direct/viewport scroll and 12×24 text/ANSI/cursor/clear checks. The cursor pixel test verifies restoring its old cell and drawing at the new position. Guest assertions cover all standard normal/bright foreground and background indices plus bold/inverse.
- UEFI OVMF mode: **1280×720 BGRX**, stride 1280 pixels, base `0x80000000`.
- Existing M12–M16 regression harness: **16/16 configurations PASS**, including BIOS/UEFI, SATA/no-SATA, reboot, CPU profiles, external ELF presence/absence, shell/process/memory checks and unchanged SATA sentinel hash.
- Screenshots include boot status, scrolled help/output and the post-clear prompt for both BIOS VGA and UEFI GOP. Startup UEFI capture confirms boot status and shell are readable together.

See `graphics-g0.1-artifacts/results.json`, `acceptance.json`, test logs, per-configuration state/serial/debug captures, and `screenshots/` for machine-readable results and evidence.

## Limitations and next work

- OVMF exposed BGRX 1280×720 only. Real UEFI RGBX and alternate dimensions/pitches were not available; raster tests cover RGBX/BGRX packing, padded pitch and bounds in memory.
- BIOS VBE and forced UEFI no-GOP paths remain unimplemented/unavailable. BIOS VGA fallback is verified.
- Font coverage is ASCII; unsupported UTF-8 bytes display as `?`. ANSI support is a deliberately small CSI subset, not a full terminal emulator.
- Runtime is BSP-only. The lock prevents re-entrant and interrupt writers from racing; a contended/re-entrant diagnostic write may be omitted from the framebuffer while remaining on serial. SMP synchronization and stress are not claimed.
- Generic `serial_write` messages are not mirrored into the graphical terminal. Main boot status, shell output and panic text are displayed; COM1 remains the full diagnostic log.
- Direct MMIO rendering has no vsync and may tear. Full-screen clear and viewport scrolling necessarily touch large regions; ordinary character updates are clipped to cell/cursor regions.

Recommended G0.2 scope: add a shared bounded log ring drained by the terminal outside interrupt context, test firmware mode/pitch variation, and add synchronized multi-CPU console ownership only when SMP exists. Keep compositor and GPU work separate.

## G1 backend extension

The G1 milestone adds an optional modern VirtIO-GPU presentation backend while retaining this console implementation and the GOP/VGA fallback. See [GRAPHICS_G1.md](GRAPHICS_G1.md) for transport, presentation, verification evidence and limitations.

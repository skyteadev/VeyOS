# VeyOS Graphics G0 — Native Framebuffer Console

Date: 2026-10-25
Branch: `feat/g0-framebuffer`

## Summary

G0 adds a small software-rendered text console for a validated UEFI GOP framebuffer, while retaining the BIOS VGA text console when no linear framebuffer is handed off. The implementation does not add GPU acceleration or a compositor.

The BIOS boot chain (`bootloader/boot.asm` → `kernel/src/trampoline.asm`) starts in VGA text mode and provides no VBE mode switch or framebuffer descriptor. G0 therefore intentionally keeps BIOS on VGA. The UEFI loader discovers GOP before `ExitBootServices`, prefers 1280×720 when available, validates the selected mode, and passes its physical base, dimensions, stride, format, and aperture size through `BootInfo`.

## Architecture

- Discovery/handoff: `uefi_loader/src/main.rs` selects a supported GOP mode (RGBX or BGRX), preferring 1280×720 then the largest valid mode. A missing/unsupported GOP mode yields an empty framebuffer descriptor.
- Mapping: `kernel/src/graphics/mod.rs` checks the firmware descriptor and maps the framebuffer in the VMM MMIO region, with NX and uncached MMIO flags. It uses checked arithmetic and rejects invalid dimensions, pitch, format, aperture bounds, and oversized mappings.
- Rasterization: `kernel/src/graphics/raster.rs` provides an allocation-free borrowed `Canvas` with clipped pixel, line, rectangle, outline, and alpha blend operations. Pixel packing explicitly handles RGBX and BGRX.
- Presentation: `FramebufferSurface` uses an optional heap shadow surface with dirty-rectangle presentation, otherwise volatile direct writes. The current 1280×720 OVMF surface is larger than the configured shadow budget, so runtime used direct MMIO rendering. The RAM self-test exercises both paths.
- Text/console: `kernel/src/vga.rs` retains the existing `Vga` shell-facing interface. Once heap and paging are ready, it activates the mapped surface, renders 8×16 bitmap glyphs, scrolls, wraps, and handles CR/LF, backspace, and tab. The palette is dark navy with sky-blue accents and light text. Unsupported non-ASCII input is rendered as `?`.
- Logging/fallback: serial logging remains independent. BIOS and failed framebuffer discovery use VGA text mode. Panic output uses the active console when available.

## Implementation and changed files

G0 source changes:

- `kernel/src/graphics/mod.rs` — mapping, surface, presentation and surface self-tests.
- `kernel/src/graphics/raster.rs` — checked raster primitives and host tests.
- `kernel/src/vga.rs` — framebuffer text console, branding and VGA fallback.
- `kernel/src/main.rs` — safe post-heap activation and graphics tests.
- `kernel/src/agfx.rs` — consumes mapped virtual framebuffer address rather than the firmware physical pointer.
- `kernel/src/boot_info.rs` — framebuffer aperture length in the boot contract.
- `kernel/src/trampoline.asm` — BIOS empty-framebuffer handoff and updated BootInfo size.
- `uefi_loader/src/main.rs` — GOP mode selection, validation, and expanded handoff.

The workspace already contained M12–M16 changes and generated artifacts before G0; they were preserved. G0 diagnostic scripts, logs, QEMU state captures and images are under `graphics-g0-artifacts/`.

## Verification

Commands run from the repository root:

```sh
timeout 120 make
timeout 120 make uefi drivers
bash graphics-g0-artifacts/build-iso.sh
rustc --edition=2021 --test kernel/src/graphics/raster.rs \
  -o /tmp/veyos-g0-raster-tests
/tmp/veyos-g0-raster-tests
timeout 120 python3 graphics-g0-artifacts/smoke.py
timeout 600 python3 graphics-g0-artifacts/verify-regression.py
```

The ISO builder writes only under `graphics-g0-artifacts/iso/`; it does not invoke the Makefile ISO target, which replaces existing build outputs. QEMU regression media are disposable artifacts; BIOS OS media use snapshot mode. No physical disk or flash command was used.

### Results

- BIOS build, UEFI loader build and driver artifact build: PASS.
- Host raster tests: 7/7 PASS. Coverage includes RGB/BGR packing, padded pitch, clipping, invalid/overflow dimensions, lines/outlines, alpha blend and layout bounds.
- QEMU smoke: BIOS VGA fallback and UEFI GOP both reached the shell. `help`, `echo`, backspace editing, tab completion/input behavior and `clear` were exercised through QMP keyboard events. Serial continued to log. Both in-kernel graphics/text self-test groups passed.
- UEFI OVMF selected **1280×720**, stride **1280 pixels**, **BGRX** (GOP pixel format 1), framebuffer base **0x80000000**, aperture **3,686,400 bytes**. Serial log has duplicated GOP value text due the loader's dual-output logger; kernel mode report and framebuffer screenshot independently confirm dimensions/format.
- BIOS path reported framebuffer unavailable and used VGA. VGA resolution was QEMU's 80×25 text console (QMP capture is 720×400 pixels).
- M15 regression harness: **16/16 configurations PASS**. The captured matrix covers BIOS/UEFI, SATA/no-SATA, normal/reboot, default/max/native CPU profiles, external ELF present/absent. Every recorded predicate was true, including shell input, VCL readiness, no panic, lifecycle/isolation/allocator checks and unchanged SATA sentinel hash. See `graphics-g0-artifacts/regression-matrix-raw.json` and per-configuration `*-state.json` files.
- Screenshots: `graphics-g0-artifacts/screenshots/bios-vga.png`, `uefi-gop.png`, and `uefi-gop-scroll.png`; raw PPM captures are alongside them. QMP state captures include CPU registers and status.

Machine-readable totals and per-criterion status are in `graphics-g0-artifacts/results.json` and `acceptance.json`.

## Test matrix and limitations

| Path/case | Result | Evidence / note |
|---|---|---|
| UEFI GOP framebuffer | PASS | OVMF 1280×720 BGRX; serial and QMP screenshot |
| BIOS VGA fallback | PASS | BIOS BootInfo has no framebuffer; VGA shell works |
| BIOS VBE framebuffer | SKIP | BIOS loader has no VBE setup or handoff; no fake GOP assumptions |
| RGBX conversion | PASS | Host unit test; current OVMF selected BGRX |
| BGRX conversion | PASS | Host unit test and real OVMF boot |
| Nonstandard pitch/clipping | PASS | Host unit tests with padded pitch and clipped primitives |
| Shadow and direct presentation | PASS | In-kernel RAM-backed test exercises both; current full-screen mode chose direct fallback |
| Unsupported GOP / forced no-GOP UEFI | SKIP | No firmware override/test shim was added; BIOS no-framebuffer fallback was exercised |
| UEFI geometry variants / real RGBX GOP mode | SKIP | Only OVMF's selected 1280×720 BGRX mode was observed |
| G0 interactive QEMU smoke | PASS | BIOS + UEFI QMP shell interaction; bounded by smoke script |
| M12–M16 regression matrix | PASS | 16/16 configurations, raw JSON and logs retained |
| M16 writable persistence suite | SKIP | G0 regression used sentinel immutability tests; no filesystem writes added by graphics change |

The framebuffer base and extent come from firmware and are validated before mapping, but this is not a general physical memory ownership database. The mapping uses the existing VMM MMIO mechanism and assumes firmware's framebuffer aperture is valid. There is no hardware page-flip/vsync; direct mode may tear. The renderer is single-threaded and is not synchronized for concurrent writers. Font support is ASCII only. BIOS VBE, dynamic mode changes, cursor/selection UI, GPU acceleration, and power-loss-safe display state are out of scope.

## G1 recommendation

Add a BIOS VBE handoff only if the boot chain can set and validate a linear mode before long mode without destabilizing the current loader. Then add a firmware-mode matrix (RGBX/BGRX, padded pitch and multiple dimensions), synchronize console writers, and assess shadow-buffer memory policy and measured presentation latency. Keep the VDG/compositor work separate from this console milestone.

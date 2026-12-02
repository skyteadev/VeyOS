# BIOS loader layout (M19.2-A.1)

This document describes the custom raw BIOS disk path in `bootloader/boot.asm`, `bootloader/stage2.asm`, and `tools/bios_loader.py`. It does not describe the UEFI path.

## Disk image contract

| LBA / offset | Bytes | Purpose |
|---|---:|---|
| LBA 0 | 512 | Stage 1; x86 boot signature `55 aa` required. |
| LBA 1–32 | 16,384 | Fixed stage-2 slot. Metadata starts at slot byte `0x100` (disk offset `0x300`). |
| LBA 33 onward | `kernel_size` bytes, sector-padded | Flat binary kernel payload. |

The packed metadata is little-endian `VYB1` version 2, a 48-byte header: magic at `+0`, version at `+4`, header size at `+8`, exact payload bytes at `+12`, kernel LBA at `+16`, rounded-up sector count at `+20`, load base at `+24`, entry address at `+28`, compiled payload capacity at `+32`, total linked memory footprint including BSS at `+36`, additive dword payload checksum at `+40`, and additive header checksum at `+44`. The loader requires the current version and fixed load/entry base; it rejects inconsistent sector counts, arithmetic overflow, unsupported capacity, invalid checksums, insufficient disk extent, and a non-RAM destination. E820 validation covers the complete linked memory footprint (payload plus BSS), not only bytes copied from disk, and rejects overlap with the bootstrap stack. The checksum detects accidental corruption and is **not** cryptographic authentication.

## Execution sequence

1. BIOS loads stage 1 at physical `0x7c00` and provides the boot drive in `DL`.
2. Stage 1 checks INT 13h Extensions (`AH=41h`) and reads exactly 32 sectors from LBA 1 to `0000:8000`. It halts with a debug/VGA error if EDD is unavailable or the read fails.
3. Stage 2 runs in real mode, captures at most 32 E820 entries at physical `0x500` (count at `0x4fc`), validates E820 response availability, validates the A20 probe locations, enables and verifies A20, then validates the versioned image header and EDD drive capacity (`AH=48h`).
4. Stage 2 validates that `[0x100000, 0x100000 + kernel_memory_size)` is covered by usable E820 RAM, where `kernel_memory_size` includes linked BSS. The interval must have no overlapping reserved E820 entry, stay below the reserved bootstrap stack and remain under the bootstrap 1 GiB identity-map ceiling. It separately validates the bootstrap stack and transfer bounce area. Firmware maps split across multiple usable entries are conservatively rejected if one entry does not cover an entire required interval.
5. EDD reads use a bounce buffer `[0x10000, 0x1fe00)`, at most 127 sectors per transfer. This is 65,024 bytes and does not cross a 64 KiB physical boundary. Each chunk is copied in protected mode to the final address; stage 2 returns through a 16-bit protected-mode code descriptor before returning to real mode for the next BIOS call. Short final chunks copy only the declared image bytes.
6. The payload checksum is computed as the bytes are copied. Only after it matches does stage 2 load the small GDT, enter 32-bit protected mode, and jump to the validated entry (currently fixed to `0x100000`). Kernel `long_mode_entry` at the first linked section builds the early page tables at `0x1000–0x3fff`, enables PAE/long mode, installs CR3, and transfers to Rust `_start`.
7. The kernel bootstrap uses stack top `0x02000000`; metadata carries linked `__kernel_end - 0x00100000`, and stage 2 verifies that footprint ends below stack base `0x01ff0000`. Linker assertions independently reject a linked kernel/BSS end that overlaps the reserved 64 KiB stack or exceeds the bootstrap identity map. The PMM reserves low 2 MiB, linked kernel memory and the bootstrap stack.

## Physical regions

| Range | Use / protection |
|---|---|
| `0x0000–0x04ff` | IVT/BIOS low memory; not allocated by the loader. |
| `0x04fc–0x0800` | E820 count plus up to 32 × 24-byte records. |
| `0x7000` / `0x107000` | One-byte A20 alias probe after each is checked as usable E820 RAM; original values are restored. |
| `0x7c00` | Stage-1 load and real-mode downward stack top. |
| `0x8000–0xbfff` | Stage-2 slot; later the kernel copies the AP SIPI trampoline to `0x8000`. |
| `0x10000–0x1fdff` | Checked EDD bounce buffer. |
| `0x100000–0x10fffff` | Kernel flat payload, maximum 16 MiB, additionally bounded by current stack base and E820. |
| `0x01ff0000–0x01ffffff` | 64 KiB bootstrap stack reservation. |

The loader itself occupies fixed legacy low memory (stage 1, stage 2 and the E820 handoff area). The kernel PMM reserves the first 2 MiB, including early page tables and the later AP trampoline, before it allocates frames. Firmware-reserved/MMIO entries overlapping the kernel, stack, bounce buffer or A20 probe cause a fail-closed rejection.

## Capacity and limits

The former stage 1 loaded nine groups of 128 sectors (589,824 bytes) starting at `0x10000`, ending at the conventional-memory boundary `0xa0000`. The current format supports a declared flat payload up to 16,777,216 bytes at 1 MiB, subject to actual E820 RAM, the 32 MiB bootstrap stack reservation and the 1 GiB early identity map. M19.2-A.1 QEMU tests loaded and entered the actual kernel with deterministic trailing payloads at the maximum tested size; this verifies loader capacity, not a kernel whose code/BSS itself was grown to 16 MiB.

Additional limits: stage-2 slot remains exactly 32 sectors; the E820 table caps at 32 entries; INT 13h EDD is required; the disk image format is raw and fixed-LBA, not a filesystem; the payload checksum is additive; there is no secure-boot signature. If any required range is absent, too small, or overlaps a reported reserved region, the loader prints `[BIOS:ERR] ...` to VGA/debugcon and halts without jumping to partial kernel contents.

## Reproduction

From repository root:

```sh
nasm -f bin bootloader/boot.asm -o /tmp/veyos-boot.bin
nasm -f bin bootloader/stage2.asm -o /tmp/veyos-stage2.bin
python3 milestone19.2-a1-artifacts/build_media.py
PYTHONPATH=tools python3 -m unittest tools/test_bios_loader.py -v
python3 milestone19.2-a1-artifacts/size_matrix.py
python3 milestone19.2-a1-artifacts/loader_rejection_tests.py
```

All QEMU disk images in the size suite are generated under `milestone19.2-a1-artifacts/` and boot with snapshot mode. No physical disk is used.

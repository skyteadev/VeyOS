# UEFI Loader Layout and Firmware Memory Ownership

The UEFI path is independent of the custom BIOS stage-1/stage-2 loader. `uefi_loader/src/main.rs` opens `kernel.elf` through `SimpleFileSystem`, validates the ELF headers and load ranges, loads linked kernel segments at their required physical addresses, obtains GOP/RSDP information, creates an identity-mapped bootstrap root, builds `BootInfo`, and then calls `ExitBootServices` before transferring to `_start` through a small identity-mapped trampoline.

## Previous firmware-specific assumptions

The failing page-table call was:

```rust
let mut pt: PhysicalAddress = 0x1000;
(bs.allocate_pages)(AllocateAddress, EfiLoaderData, 6, &mut pt)
```

`AllocateAddress` is UEFI `AllocateType = 2`, `EfiLoaderData` is `MemoryType = 2`, and the request was physical `0x1000`, six contiguous 4 KiB pages (24,576 bytes), covering `[0x1000, 0x7000)`. The loader required the returned address to equal `0x1000`; the reported VMware status `EFI_NOT_FOUND` means firmware could not satisfy that exact physical request. The loader then had other fixed low-memory requests for trampoline `0x7000`, optional page table `0x8000`, BootInfo `0x7e00`, and E820 records at `0x9000`; it also pinned the bootstrap stack at `[0x01ff0000, 0x02000000)`. Those values were implementation assumptions, not UEFI guarantees.

No VMware 26H1 `GetMemoryMap` capture or firmware trace was present in the workspace, so the precise VMware descriptor covering `0x1000` cannot be stated from current evidence. `EFI_NOT_FOUND` establishes that the exact allocation was unavailable, but does not by itself distinguish a reserved descriptor from a firmware policy restriction. The loader now emits every descriptor (`type`, physical start, page count, attributes) and each allocation request over COM1 before `ExitBootServices`, so the VMware reproduction below can capture the actual map.

## Current allocation contract

The current loader uses `AllocateMaxAddress` (`AllocateType = 1`) with `EfiLoaderData` for the UEFI bootstrap objects. Each returned allocation is checked for page alignment, checked-size arithmetic, a minimum physical address of 2 MiB, and an exclusive end no greater than 1 GiB. This avoids IVT/BIOS low memory and keeps all bootstrap objects covered by the initial identity map and within the current PMM's physical-address limit. A request that cannot be satisfied fails with a diagnostic; there is no fallback to an unchecked pointer.

| Object | Allocation | Current ownership after handoff |
| --- | --- | --- |
| PML4 + PDPT + four PDs | 6 contiguous pages, dynamically selected | Retained by EfiLoaderData descriptor; used as initial CR3 until kernel VMM replaces it |
| Kernel bootstrap stack | 16 contiguous pages, dynamically selected | Range is in BootInfo and explicitly reserved by PMM; EfiLoaderData remains reserved |
| Long-mode jump trampoline | 1 dynamically selected page | EfiLoaderData remains reserved; used once after ExitBootServices |
| BootInfo + translated E820 map | 4 dynamically selected pages; room for 512 descriptors | BootInfo and map remain EfiLoaderData/reserved |
| Extra framebuffer PD | 1 dynamic page only when GOP lies above 4 GiB | EfiLoaderData remains reserved |
| Optional `demo.adrv` | Dynamic `AllocateMaxAddress`; skipped safely if unavailable | Actual returned range is carried in BootInfo and reserved |
| Linked ELF load span | Exact `AllocateAddress` at validated ELF `p_paddr` range | Required by the current non-relocatable ELF layout; remains checked and logged |

The initial page tables preserve the existing identity mapping for physical addresses `[0, 4 GiB)` using 2 MiB pages. A framebuffer above 4 GiB gets one extra PD only if its full aperture fits within a single additional 1 GiB PDPT slot; otherwise GOP is disabled and VGA fallback is used. The loader does not silently create a partial mapping.

The BootInfo ABI is 88 bytes. It now carries `kernel_stack_base` and `kernel_stack_top`; BIOS fills the existing 64 KiB stack range `[0x01ff0000, 0x02000000)`, while UEFI passes its dynamically allocated range. Kernel startup validates the 2 MiB minimum, alignment, size and 1 GiB PMM ceiling before using the handoff. The root VCL thread borrows that exact stack, TSS.RSP0 is published from it, and PMM reserves the range.

## Memory map translation and ownership

The loader re-reads the memory map after all persistent allocations. Every descriptor is validated for page-size and address arithmetic before conversion. UEFI LoaderData (type 2) maps to E820 reserved (type 2), so the live page tables, trampoline, stack, handoff structure/map, kernel ELF allocation, and other loader-owned buffers cannot be returned to PMM as free RAM. LoaderCode (type 1), BootServicesCode/Data (types 3/4), and Conventional (type 7) are available to PMM only after successful `ExitBootServices`; ACPI reclaimable (9) and NVS (10) retain separate E820 categories. Unknown/runtime/device types remain reserved.

The 512-entry translated-map capacity is checked. If firmware reports more descriptors, the loader halts before handoff instead of truncating the map. The firmware map printed for diagnosis is an earlier diagnostic snapshot; the map used by the kernel is freshly fetched for each `ExitBootServices` attempt.

Conservative ownership has a RAM cost: all UEFI LoaderData descriptors, including temporary loader pools that the kernel no longer needs, remain unavailable to PMM for this boot. This avoids guessing which pages are still live, at the cost of some reclaimable memory. A later reclamation protocol can narrow this to explicit live ranges after its ownership guarantees are tested.

## ExitBootServices sequence

The loader first probes map size, allocates a map buffer with descriptor headroom, and then makes up to four attempts. Each attempt obtains a fresh `GetMemoryMap` key, validates and translates that exact descriptor array, writes BootInfo, and calls `ExitBootServices` without another Boot Service in between. If the map buffer is too small, it grows the buffer and restarts with a fresh key. If firmware rejects a stale key, the next attempt refreshes and retranslates the map. A successful return is logged after boot services are gone; failure after the bounded retries halts before jumping to the kernel. QEMU evidence records one successful attempt.

## QEMU evidence and VMware reproduction

QEMU 11.1.3 with OVMF (`/usr/share/edk2/x64/OVMF.4m.fd`) reported 112 descriptors at 48 bytes each. The final-matrix serial dump is `milestone19.2-a1-artifacts/uefi-loader-fix/serial/matrix-uefi-kvm-1.log`; a focused earlier smoke is retained as `uefi-final-kvm-1.log`. In that map, descriptor type 7 spans `[0, 0x87000)`, so the tested QEMU map includes low conventional memory. This makes the old fixed request plausibly satisfiable there, but does not prove behavior across QEMU versions or firmware. The current run allocated BootInfo/map at `0x06080000`, page tables at `0x05fcb000`, stack at `0x05fbb000`, and trampoline at `0x0616b000`. Each allocation was below 1 GiB, `_start` ran, and `[SHELL] prompt ready` followed. This confirms QEMU behavior only; VMware's exact memory map remains unverified.

Rebuild and rerun the isolated QEMU matrix with:

```sh
make uefi-allocation-host-tests
make m19.2-a1-build
make m19.2-a1-uefi-qemu-matrix
```

The dedicated matrix uses QEMU BIOS and UEFI at 1/2/4 vCPUs on KVM and TCG, stores logs in `milestone19.2-a1-artifacts/uefi-loader-fix/serial/`, and writes its own `boot-matrix.json` without replacing earlier M19.2-A.1 evidence. The wider SATA regression was run with:

```sh
timeout 900 python3 milestone19.2-a1-artifacts/uefi-loader-fix/m16-regression/verify-regression.py
```

It uses a disposable SATA sentinel image and the current M19.2-A.1 media. The captured run has two prompt-marker-only failures, recorded in `regression-matrix.json`; they are not reported as PASS.

To reproduce on VMware Workstation 26H1:

1. Use a copy of the affected VM or a disposable VM. Keep its original RAM and CPU settings unchanged; this test does not require increasing RAM.
2. Set firmware to UEFI and disable Secure Boot only if the VM otherwise refuses the unsigned development loader.
3. Attach `milestone19.2-a1-artifacts/media/veyos-uefi.iso` as the CD/DVD and connect it at power-on.
4. Add a virtual serial port configured to write output to a new file, connected at power-on (the loader writes COM1 diagnostics). Do not attach a physical disk or raw host device.
5. Boot and retain the serial file. Confirm the `[UEFI:MAP]` descriptor count and records, `[UEFI:ALLOC]` requests/results, `[UEFI] ExitBootServices succeeded`, `[KERN] _start reached`, and `[SHELL] prompt ready` lines.
6. To compare against the old failure, record the original VM memory/firmware configuration and the original `EFI_NOT_FOUND` trace separately. Do not reintroduce the fixed `0x1000` allocation into a normal boot image.

No VMware executable or VMware firmware runtime is available in this Arch/WSL2 workspace. Therefore the 26H1 reproduction is currently **SKIP**, not PASS. Attach the captured serial log to `milestone19.2-a1-artifacts/uefi-loader-fix/` and compare the descriptor covering low memory with the new dynamic allocation results.

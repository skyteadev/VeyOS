[BITS 32]

extern _start
extern __bss_start
extern __bss_end

section .text._long_mode_entry

global long_mode_entry
long_mode_entry:
    cli
    cld

    ; Zero out early page table region: 0x1000–0x3FFF (3 × 4KB)
    mov  edi, 0x1000
    xor  eax, eax
    mov  ecx, (3 * 4096) / 4
    rep  stosd

    ; PML4[0] → PDPT @ 0x2000 (Present | Writable)
    mov  dword [0x1000], 0x2003
    mov  dword [0x1004], 0

    ; PDPT[0] → PD @ 0x3000 (Present | Writable)
    mov  dword [0x2000], 0x3003
    mov  dword [0x2004], 0

    ; Identity-map 0–1GB with 512 × 2MB pages (PS=1, RW=1, P=1)
    mov  edi, 0x3000
    mov  eax, 0x83
    mov  ecx, 512
.pd_fill:
    mov  dword [edi],   eax
    mov  dword [edi+4], 0
    add  eax, 0x200000
    add  edi, 8
    loop .pd_fill

    ; Load 64-bit GDT
    lgdt [gdt64_ptr]

    ; Enable PAE (CR4 bit 5)
    mov  eax, cr4
    or   eax, (1 << 5)
    mov  cr4, eax

    ; Load PML4 into CR3
    mov  eax, 0x1000
    mov  cr3, eax

    ; Enable Long Mode and SYSCALL/SYSRET (SCE) in EFER (MSR 0xC0000080 bit 8 & bit 0)
    mov  ecx, 0xC0000080
    rdmsr
    or   eax, (1 << 8) | 1
    wrmsr

    ; Enable paging (CR0 bit 31) to activate Long Mode
    mov  eax, cr0
    or   eax, (1 << 31)
    mov  cr0, eax

    ; Far return to reload CS = 0x08 and enter 64-bit mode
    push dword 0x08
    mov  eax, long_mode_64
    push eax
    retf

align 8
gdt64:
    dq  0x0000000000000000          ; 0x00: null descriptor

    ; 0x08: 64-bit code — access=0x9A (P|DPL0|S|exec+read), flags=0xA0 (G=1 L=1 D=0)
    dw  0x0000, 0x0000
    db  0x00, 0x9A, 0xA0, 0x00

    ; 0x10: data/stack — access=0x92 (P|DPL0|S|read+write), flags=0xCF (G=1 B=1)
    dw  0xFFFF, 0x0000
    db  0x00, 0x92, 0xCF, 0x00
gdt64_end:

gdt64_ptr:
    dw  gdt64_end - gdt64 - 1      ; limit
    dd  gdt64                       ; 32-bit base (kernel is in low 4GB)

; Embedded BootInfo structure for BIOS boot path (88 bytes, #[repr(C)])
align 8
bios_boot_info:
    dq 0x0500                       ; memory_map pointer (E820 entries at 0x0500)
    dq 0                            ; memory_map_count (populated from 0x04FC)
    ; FramebufferInfo:
    dq 0                            ; framebuffer base = 0 (signals BIOS VGA text mode)
    dd 0                            ; width = 0
    dd 0                            ; height = 0
    dd 0                            ; stride = 0
    dd 0                            ; pixel_format = 0
    dq 0                            ; framebuffer size = 0 (no linear framebuffer)
    ; BootDriverInfo:
    dq 0                            ; boot_driver base = 0
    dq 0                            ; boot_driver length = 0
    dq 0                            ; rsdp_address = 0 (BIOS discovery scans firmware regions)
    dq 0x01FF0000                   ; kernel_stack_base
    dq 0x02000000                   ; kernel_stack_top

[BITS 64]
long_mode_64:
    mov  ax, 0x10
    mov  ds, ax
    mov  es, ax
    mov  fs, ax
    mov  gs, ax
    mov  ss, ax
    ; Keep the live bootstrap stack above the BIOS 16 MiB load window.
    mov  rsp, 0x02000000
    xor  rbp, rbp
    cld

    ; Zero out .bss section before calling Rust kernel entry
    mov  rdi, __bss_start
    mov  rcx, __bss_end
    sub  rcx, rdi
    xor  eax, eax
    rep  stosb

    ; Read E820 entry count stored at physical 0x04FC by boot.asm
    movzx eax, word [0x04FC]
    mov  [bios_boot_info + 8], rax

    ; Set up 1st parameter (RDI) for System V AMD64 ABI: &'static BootInfo
    lea  rdi, [bios_boot_info]

    call _start
.halt:
    cli
    hlt
    jmp  .halt

; INIT/SIPI AP trampoline. Copied to physical 0x8000; SIPI vector is 0x08.
; Configuration block is serialized by the BSP at physical 0x9000.
; The AP loads the BSP's already initialized CR3 and enters the kernel in long mode.

BITS 16
ORG 0x8000

ap_trampoline_start:
    cli
    cld
    xor ax, ax
    mov ds, ax
    mov es, ax
    lgdt [ap_gdt_pointer]

    mov eax, [0x9000]
    mov cr3, eax
    mov eax, cr4
    or eax, (1 << 5) | (1 << 9) | (1 << 10) ; PAE, OSFXSR, OSXMMEXCPT
    mov cr4, eax

    mov ecx, 0xC0000080              ; EFER
    rdmsr
    or eax, (1 << 8) | 1             ; LME + SCE
    cmp dword [0x9030], 0
    je .no_nxe
    mov eax, 0x80000000
    xor ecx, ecx
    cpuid
    cmp eax, 0x80000001
    jb .no_nxe
    mov eax, 0x80000001
    xor ecx, ecx
    cpuid
    test edx, (1 << 20)              ; AP must independently advertise NX
    jz .no_nxe
    mov ecx, 0xC0000080
    rdmsr
    or eax, (1 << 8) | 1 | (1 << 11)
.no_nxe:
    mov ecx, 0xC0000080
    wrmsr

    mov eax, cr0
    or eax, (1 << 0) | (1 << 31)    ; protected mode + paging
    mov cr0, eax
    jmp 0x08:ap_long_mode

BITS 64
ap_long_mode:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    xor eax, eax
    mov fs, ax
    mov gs, ax
    mov rsp, [abs 0x9008]
    and rsp, -16
    sub rsp, 8                       ; SysV C/Rust function-entry alignment
    xor rbp, rbp
    mov edi, [abs 0x9010]            ; logical CPU index
    mov esi, [abs 0x9018]            ; expected xAPIC ID
    mov rax, [abs 0x9020]            ; AP-local Rust entry point
    jmp rax

align 8
ap_gdt:
    dq 0x0000000000000000
    dq 0x00AF9A000000FFFF             ; 0x08: 64-bit ring-0 code
    dq 0x00CF92000000FFFF             ; 0x10: ring-0 data
ap_gdt_end:
ap_gdt_pointer:
    dw ap_gdt_end - ap_gdt - 1
    dd ap_gdt

ap_trampoline_end:

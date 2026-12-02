; VeyOS BIOS stage 2. Loaded at physical 0x8000 by the signed stage-1 sector.
; INT 13h reads use a bounded low-memory bounce buffer; protected mode copies
; each chunk to the validated kernel destination above 1 MiB.
[BITS 16]
[ORG 0x8000]

STAGE2_LBA             equ 1
STAGE2_SECTORS         equ 32
KERNEL_LBA_EXPECTED    equ 33
KERNEL_LOAD_BASE       equ 0x00100000
KERNEL_CAPACITY        equ 0x01000000
KERNEL_IDENTITY_LIMIT  equ 0x40000000
KERNEL_STACK_TOP       equ 0x02000000
KERNEL_STACK_BASE      equ 0x01FF0000
KERNEL_STACK_SIZE      equ 0x00010000
E820_COUNT_ADDR        equ 0x04FC
E820_BASE              equ 0x0500
E820_MAX               equ 32
; Largest whole-sector EDD transfer that stays within one 64 KiB window.
BOUNCE_SEG             equ 0x1000
BOUNCE_PHYS            equ 0x00010000
BOUNCE_END             equ 0x0001FE00
CHUNK_SECTORS          equ 127
META                   equ 0x8100
META_VERSION           equ META + 4
META_HEADER_SIZE       equ META + 8
META_KERNEL_SIZE       equ META + 12
META_KERNEL_LBA        equ META + 16
META_KERNEL_SECTORS    equ META + 20
META_LOAD_BASE         equ META + 24
META_ENTRYPOINT        equ META + 28
META_CAPACITY          equ META + 32
META_MEMORY_SIZE       equ META + 36
META_CONTENT_SUM       equ META + 40
META_CHECKSUM          equ META + 44
META_BYTES             equ 48

stage2_start:
    jmp stage2_main
    nop

; Build tooling replaces this fixed header with checksummed image metadata.
times 0x100 - ($ - $$) db 0
metadata:
    db 'VYB1'
    dd 2, META_BYTES, 0, KERNEL_LBA_EXPECTED, 0
    dd KERNEL_LOAD_BASE, KERNEL_LOAD_BASE, KERNEL_CAPACITY, 0, 0, 0

stage2_main:
    cli
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov sp, 0x7C00
    mov [boot_drive], dl
    sti

    mov si, msg_stage2
    call print_string

    call collect_e820
    jc error_e820

    ; A20 probing briefly writes two bytes. Require both the low alias target
    ; and the high physical byte to be ordinary usable RAM first.
    mov dword [range_start], 0x00007000
    mov dword [range_end], 0x00007001
    call validate_e820_range
    jc error_memory
    mov dword [range_start], 0x00107000
    mov dword [range_end], 0x00107001
    call validate_e820_range
    jc error_memory

    call enable_a20
    jc error_a20

    call validate_metadata
    jc error_metadata

    call validate_drive_size
    jc error_disk_size

    ; This range is disjoint from stage 2, its stack and the final kernel image.
    mov dword [range_start], BOUNCE_PHYS
    mov dword [range_end], BOUNCE_END
    call validate_e820_range
    jc error_bounce

    mov eax, [META_LOAD_BASE]
    cmp eax, KERNEL_LOAD_BASE
    jne error_range
    mov edx, [META_MEMORY_SIZE]
    cmp edx, [META_KERNEL_SIZE]
    jb error_range
    add edx, eax
    jc error_range
    cmp edx, KERNEL_STACK_BASE
    ja error_range
    cmp edx, KERNEL_IDENTITY_LIMIT
    ja error_range
    mov [range_start], eax
    mov [range_end], edx
    call validate_e820_range
    jc error_memory

    mov dword [range_start], KERNEL_STACK_BASE
    mov dword [range_end], KERNEL_STACK_TOP
    call validate_e820_range
    jc error_stack

    mov si, msg_validated
    call print_string

    mov eax, [META_KERNEL_SIZE]
    mov [remaining_bytes], eax
    mov eax, [META_KERNEL_SECTORS]
    mov [remaining_sectors], eax
    mov eax, [META_KERNEL_LBA]
    mov [current_lba], eax
    mov eax, [META_LOAD_BASE]
    mov [current_destination], eax
    mov dword [image_sum], 0

read_next_chunk:
    cmp dword [remaining_sectors], 0
    je verify_image

    mov eax, [remaining_sectors]
    cmp eax, CHUNK_SECTORS
    jbe .count_ready
    mov eax, CHUNK_SECTORS
.count_ready:
    mov [chunk_sectors], ax
    mov word [dap + 2], ax
    mov word [dap + 4], 0
    mov word [dap + 6], BOUNCE_SEG
    mov eax, [current_lba]
    mov [dap + 8], eax
    mov dword [dap + 12], 0

    mov si, dap
    mov dl, [boot_drive]
    mov ah, 0x42
    int 0x13
    jc error_read

    movzx eax, word [chunk_sectors]
    shl eax, 9
    cmp eax, [remaining_bytes]
    jbe .bytes_ready
    mov eax, [remaining_bytes]
.bytes_ready:
    mov [copy_bytes], eax
    mov eax, [current_destination]
    mov [copy_destination], eax

    cli
    lgdt [gdt_descriptor]
    mov eax, cr0
    or eax, 1
    mov cr0, eax
    jmp dword 0x08:protected_copy

[BITS 32]
protected_copy:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov esp, 0x7C00
    cld
    mov esi, BOUNCE_PHYS
    mov edi, [copy_destination]
    mov ecx, [copy_bytes]
    mov ebx, ecx
    shr ecx, 2
.copy_dwords:
    test ecx, ecx
    jz .copy_tail
    mov eax, [esi]
    add [image_sum], eax
    mov [edi], eax
    add esi, 4
    add edi, 4
    dec ecx
    jmp .copy_dwords
.copy_tail:
    and ebx, 3
    xor ecx, ecx
.copy_bytes_loop:
    test ebx, ebx
    jz .copy_complete
    movzx eax, byte [esi]
    mov [edi], al
    mov edx, eax
    shl edx, cl
    add [image_sum], edx
    inc esi
    inc edi
    add cl, 8
    dec ebx
    jmp .copy_bytes_loop
.copy_complete:
    ; Switch through a 16-bit protected-mode code descriptor before clearing PE.
    ; This guarantees the subsequent BIOS-facing code is decoded with CS.D=0.
    jmp word 0x18:protected_exit_real

[BITS 16]
protected_exit_real:
    mov eax, cr0
    and eax, 0xFFFFFFFE
    mov cr0, eax
    jmp 0x0800:(real_copy_complete - $$)

real_copy_complete:
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov sp, 0x7C00
    sti

    mov eax, [copy_bytes]
    sub [remaining_bytes], eax
    add [current_destination], eax
    movzx eax, word [chunk_sectors]
    sub [remaining_sectors], eax
    add [current_lba], eax
    jmp read_next_chunk

verify_image:
    mov eax, [image_sum]
    cmp eax, [META_CONTENT_SUM]
    jne error_payload

    mov si, msg_loaded
    call print_string

    cli
    lgdt [gdt_descriptor]
    mov eax, cr0
    or eax, 1
    mov cr0, eax
    jmp dword 0x08:KERNEL_LOAD_BASE

; Validate the fixed, versioned header and all derived arithmetic before reads.
validate_metadata:
    cmp dword [META], 0x31425956       ; "VYB1"
    jne .invalid
    cmp dword [META_VERSION], 2
    jne .invalid
    cmp dword [META_HEADER_SIZE], META_BYTES
    jne .invalid
    mov eax, [META_VERSION]
    add eax, [META_HEADER_SIZE]
    add eax, [META_KERNEL_SIZE]
    add eax, [META_KERNEL_LBA]
    add eax, [META_KERNEL_SECTORS]
    add eax, [META_LOAD_BASE]
    add eax, [META_ENTRYPOINT]
    add eax, [META_CAPACITY]
    add eax, [META_MEMORY_SIZE]
    add eax, [META_CONTENT_SUM]
    add eax, [META_CHECKSUM]
    test eax, eax
    jnz .invalid
    cmp dword [META_CAPACITY], KERNEL_CAPACITY
    jne .invalid
    cmp dword [META_LOAD_BASE], KERNEL_LOAD_BASE
    jne .invalid
    cmp dword [META_ENTRYPOINT], KERNEL_LOAD_BASE
    jne .invalid
    cmp dword [META_KERNEL_LBA], KERNEL_LBA_EXPECTED
    jne .invalid
    mov eax, [META_KERNEL_SIZE]
    test eax, eax
    jz .invalid
    cmp eax, KERNEL_CAPACITY
    ja .invalid
    add eax, 511
    jc .invalid
    shr eax, 9
    cmp eax, [META_KERNEL_SECTORS]
    jne .invalid
    clc
    ret
.invalid:
    stc
    ret

; Query EDD drive geometry and reject a truncated image before the first load.
validate_drive_size:
    mov word [drive_parameters], 0x1E
    mov si, drive_parameters
    mov dl, [boot_drive]
    mov ah, 0x48
    int 0x13
    jc .invalid
    cmp word [drive_parameters + 24], 512
    jne .invalid
    mov eax, [META_KERNEL_LBA]
    add eax, [META_KERNEL_SECTORS]
    jc .invalid
    cmp dword [drive_parameters + 20], 0
    jne .valid
    cmp dword [drive_parameters + 16], eax
    jb .invalid
.valid:
    clc
    ret
.invalid:
    stc
    ret

; E820 range policy: require a single type-1 entry to contain the whole range,
; and reject any overlapping non-usable entry. The bootstrap stack is checked
; independently. Firmware maps that fragment a required range fail closed.
validate_e820_range:
    push ax
    push bx
    push cx
    push dx
    push si
    mov byte [range_found], 0
    mov cx, [E820_COUNT_ADDR]
    mov si, E820_BASE
.entry:
    test cx, cx
    jz .finish
    cmp dword [si + 4], 0
    jne .next                         ; Above 4 GiB cannot overlap this kernel.
    mov eax, [si]
    mov ebx, [si + 8]
    test ebx, ebx
    jz .next
    mov edx, eax
    add edx, ebx
    jc .end_saturated
    cmp dword [si + 12], 0
    jne .end_saturated
    jmp .check_type
.end_saturated:
    mov edx, 0xFFFFFFFF
.check_type:
    cmp dword [si + 16], 1
    jne .reserved
    cmp eax, [range_start]
    ja .next
    cmp edx, [range_end]
    jb .next
    mov byte [range_found], 1
    jmp .next
.reserved:
    cmp eax, [range_end]
    jae .next
    cmp edx, [range_start]
    jbe .next
    jmp .unsafe
.next:
    add si, 24
    dec cx
    jmp .entry
.finish:
    cmp byte [range_found], 1
    jne .unsafe
    clc
    jmp .return
.unsafe:
    stc
.return:
    pop si
    pop dx
    pop cx
    pop bx
    pop ax
    ret

collect_e820:
    mov word [E820_COUNT_ADDR], 0
    xor ebx, ebx
    xor bp, bp
    mov di, E820_BASE
.next:
    cmp bp, E820_MAX
    jae .overflow
    xor ax, ax
    mov es, ax
    mov dword [es:di + 20], 1
    mov eax, 0xE820
    mov ecx, 24
    mov edx, 0x534D4150
    push bp
    int 0x15
    pop bp
    jc .done
    cmp eax, 0x534D4150
    jne .done
    inc bp
    add di, 24
    test ebx, ebx
    jnz .next
.done:
    test bp, bp
    jz .invalid
    mov [E820_COUNT_ADDR], bp
    clc
    ret
.overflow:
    stc
    ret
.invalid:
    stc
    ret

enable_a20:
    in al, 0x92
    or al, 2
    and al, 0xFE
    out 0x92, al
    call check_a20
    jnc .enabled
    call enable_a20_kbc
    jc .failed
    call check_a20
    jc .failed
.enabled:
    clc
    ret
.failed:
    stc
    ret

enable_a20_kbc:
    call wait_kbc_input
    jc .failed
    mov al, 0xAD
    out 0x64, al
    call wait_kbc_input
    jc .failed
    mov al, 0xD0
    out 0x64, al
    call wait_kbc_output
    jc .failed
    in al, 0x60
    push ax
    call wait_kbc_input
    jc .failed_pop
    mov al, 0xD1
    out 0x64, al
    call wait_kbc_input
    jc .failed_pop
    pop ax
    or al, 2
    out 0x60, al
    call wait_kbc_input
    jc .failed
    mov al, 0xAE
    out 0x64, al
    clc
    ret
.failed_pop:
    pop ax
.failed:
    stc
    ret

wait_kbc_input:
    mov cx, 0xFFFF
.loop:
    in al, 0x64
    test al, 2
    jz .ready
    loop .loop
    stc
    ret
.ready:
    clc
    ret

wait_kbc_output:
    mov cx, 0xFFFF
.loop:
    in al, 0x64
    test al, 1
    jnz .ready
    loop .loop
    stc
    ret
.ready:
    clc
    ret

; CF=1 only when 0x7000 aliases its +1MiB address.
check_a20:
    push ds
    push es
    push si
    push di
    xor ax, ax
    mov ds, ax
    mov ax, 0xFFFF
    mov es, ax
    mov si, 0x7000
    mov di, 0x7010                 ; FFFF:7010 = physical 0x107000.
    mov al, [ds:si]
    push ax
    mov al, [es:di]
    push ax
    mov byte [ds:si], 0
    mov byte [es:di], 0xFF
    cmp byte [ds:si], 0xFF
    pop ax
    mov [es:di], al
    pop ax
    mov [ds:si], al
    pop di
    pop si
    pop es
    pop ds
    je .disabled
    clc
    ret
.disabled:
    stc
    ret

print_string:
    pusha
    mov dx, 0x00E9
.next:
    lodsb
    test al, al
    jz .done
    out dx, al
    mov ah, 0x0E
    mov bx, 0x0007
    int 0x10
    jmp .next
.done:
    popa
    ret

halt_error:
    call print_string
    cli
.halt:
    hlt
    jmp .halt

error_a20:       mov si, msg_a20_error       ; A20 unavailable
                 jmp halt_error
error_e820:      mov si, msg_e820_error      ; E820 unavailable or over capacity
                 jmp halt_error
error_metadata:  mov si, msg_metadata_error  ; Invalid/version/checksum/size
                 jmp halt_error
error_disk_size: mov si, msg_disk_size_error ; Missing/truncated disk extent
                 jmp halt_error
error_range:     mov si, msg_range_error     ; Overflow/overlap/map coverage
                 jmp halt_error
error_memory:    mov si, msg_memory_error    ; Kernel range not usable RAM
                 jmp halt_error
error_stack:     mov si, msg_stack_error     ; Bootstrap stack not usable RAM
                 jmp halt_error
error_bounce:    mov si, msg_bounce_error    ; EDD bounce range not usable RAM
                 jmp halt_error
error_read:      mov si, msg_read_error      ; EDD read failed
                 jmp halt_error
error_payload:   mov si, msg_payload_error   ; Checksum mismatch after load
                 jmp halt_error

gdt_start:
    dq 0
gdt_code:
    dw 0xFFFF
    dw 0
    db 0
    db 0x9A
    db 0xCF
    db 0
gdt_data:
    dw 0xFFFF
    dw 0
    db 0
    db 0x92
    db 0xCF
    db 0
gdt_code16:
    dw 0xFFFF
    dw 0
    db 0
    db 0x9A
    db 0x8F                         ; 16-bit code segment (G=1, D=0).
    db 0
gdt_end:
gdt_descriptor:
    dw gdt_end - gdt_start - 1
    dd gdt_start

boot_drive:          db 0
chunk_sectors:       dw 0
remaining_bytes:     dd 0
remaining_sectors:   dd 0
current_lba:         dd 0
current_destination: dd 0
copy_bytes:          dd 0
copy_destination:    dd 0
image_sum:           dd 0
range_start:         dd 0
range_end:           dd 0
range_found:         db 0
align 2
dap:
    db 0x10, 0
    dw 0
    dw 0
    dw 0
    dd 0
    dd 0
drive_parameters: times 30 db 0

msg_stage2:       db '[BIOS] stage2 online', 13, 10, 0
msg_validated:    db '[BIOS] metadata, disk and E820 validated', 13, 10, 0
msg_loaded:       db '[BIOS] image copied and checksum verified; entering kernel', 13, 10, 0
msg_a20_error:    db '[BIOS:ERR] A20 unavailable', 13, 10, 0
msg_e820_error:   db '[BIOS:ERR] E820 unavailable/too many entries', 13, 10, 0
msg_metadata_error: db '[BIOS:ERR] invalid kernel metadata/size', 13, 10, 0
msg_disk_size_error: db '[BIOS:ERR] disk extent missing or truncated', 13, 10, 0
msg_range_error:  db '[BIOS:ERR] kernel range invalid/overlapping', 13, 10, 0
msg_memory_error: db '[BIOS:ERR] kernel destination not usable RAM', 13, 10, 0
msg_stack_error:  db '[BIOS:ERR] bootstrap stack not usable RAM', 13, 10, 0
msg_bounce_error: db '[BIOS:ERR] EDD bounce buffer not usable RAM', 13, 10, 0
msg_read_error:   db '[BIOS:ERR] disk read failed', 13, 10, 0
msg_payload_error: db '[BIOS:ERR] kernel payload checksum mismatch', 13, 10, 0

times 0x4000 - ($ - $$) db 0

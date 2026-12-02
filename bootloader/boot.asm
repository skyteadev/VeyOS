; VeyOS BIOS stage 1: load the fixed, small stage-2 slot with EDD LBA reads.
; Kernel size discovery, E820 validation and high-memory loading are stage-2 work.
[BITS 16]
[ORG 0x7C00]

STAGE2_SECTORS equ 32
STAGE2_BUFFER  equ 0x8000

boot_start:
    cli
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov sp, 0x7C00
    mov [boot_drive], dl
    sti

    ; Verify INT 13h Extensions and the LBA packet interface before reading.
    mov bx, 0x55AA
    mov ah, 0x41
    mov dl, [boot_drive]
    int 0x13
    jc error_edd
    cmp bx, 0xAA55
    jne error_edd
    test cx, 1
    jz error_edd

    mov word [dap + 2], STAGE2_SECTORS
    mov word [dap + 4], STAGE2_BUFFER
    mov word [dap + 6], 0
    mov dword [dap + 8], 1
    mov dword [dap + 12], 0
    mov si, dap
    mov ah, 0x42
    mov dl, [boot_drive]
    int 0x13
    jc error_stage2

    mov dl, [boot_drive]
    jmp 0x0000:STAGE2_BUFFER

error_edd:
    mov si, msg_edd
    jmp halt_error
error_stage2:
    mov si, msg_stage2
halt_error:
    call print_string
    cli
.halt:
    hlt
    jmp .halt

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

boot_drive: db 0
dap:
    db 0x10, 0
    dw 0
    dw 0
    dw 0
    dd 0
    dd 0
msg_edd:   db '[BIOS:ERR] INT 13h extensions unavailable', 13, 10, 0
msg_stage2: db '[BIOS:ERR] stage2 read failed', 13, 10, 0

times 510 - ($ - $$) db 0
dw 0xAA55

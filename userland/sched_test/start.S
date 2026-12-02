.intel_syntax noprefix
.global _start
.extern main

.text
_start:
    xor rbp, rbp
    pop rdi
    mov rsi, rsp
    and rsp, -16
    call main
    mov edi, eax
    mov eax, 60
    syscall
1:
    hlt
    jmp 1b

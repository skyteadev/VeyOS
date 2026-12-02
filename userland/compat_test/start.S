.intel_syntax noprefix
.global _start
.extern main
.section .text._start
_start:
    xor rbp, rbp
    mov rdi, [rsp]
    lea rsi, [rsp+8]
    lea rdx, [rsi+rdi*8+8]
    and rsp, -16
    call main
    mov edi, eax
#ifdef NATIVE
    mov eax, 16
#else
    mov eax, 60
#endif
    syscall
    ud2
.section .note.GNU-stack,"",@progbits

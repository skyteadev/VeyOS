//! Architecture-specific CPU context switching and register management.

use crate::vcl::thread::CpuContext;

const _: () = {
    assert!(core::mem::size_of::<CpuContext>() == 168);
};

/// Perform low-level CPU context switch from `prev_ctx` to `next_ctx`.
///
/// # Safety
/// Both pointers must remain live and mapped in both CR3s. Interrupts must be
/// disabled until IRETQ. This is a SysV cooperative call: only callee-saved
/// registers are required at its continuation; interrupt frames save all GPRs.
#[unsafe(naked)]
pub unsafe extern "C" fn switch_context(prev_ctx: *mut CpuContext, next_ctx: *const CpuContext) {
    core::arch::naked_asm!(
        // RDI = prev_ctx, RSI = next_ctx

        // 1. Save general registers of previous thread into prev_ctx
        "mov [rdi + 0], r15",
        "mov [rdi + 8], r14",
        "mov [rdi + 16], r13",
        "mov [rdi + 24], r12",
        "mov [rdi + 32], r11",
        "mov [rdi + 40], r10",
        "mov [rdi + 48], r9",
        "mov [rdi + 56], r8",
        "mov [rdi + 64], rbp",
        "mov [rdi + 72], rdi",
        "mov [rdi + 80], rsi",
        "mov [rdi + 88], rdx",
        "mov [rdi + 96], rcx",
        "mov [rdi + 104], rbx",
        "mov [rdi + 112], rax",
        // Save RIP (return address from call on top of stack)
        "mov rax, [rsp]",
        "mov [rdi + 120], rax",
        // Save CS
        "mov rax, cs",
        "mov [rdi + 128], rax",
        // Save RFLAGS
        "pushfq",
        "pop rax",
        "mov [rdi + 136], rax",
        // Save RSP (stack pointer after caller return address)
        "lea rax, [rsp + 8]",
        "mov [rdi + 144], rax",
        // Save SS
        "mov rax, ss",
        "mov [rdi + 152], rax",
        // Save CR3
        "mov rax, cr3",
        "mov [rdi + 160], rax",
        // 2. Switch address space if next_ctx has a valid non-zero CR3 different from current
        "mov rax, [rsi + 160]", // next CR3
        "test rax, rax",
        "jz 1f",
        "mov rdx, cr3",
        "cmp rax, rdx",
        "je 1f",
        "mov cr3, rax",
        "1:",
        // IRETQ restores the complete target atomically, including IF, for both CPLs.
        // Build iretq frame
        "push qword ptr [rsi + 152]", // SS
        "push qword ptr [rsi + 144]", // RSP
        "push qword ptr [rsi + 136]", // RFLAGS
        "push qword ptr [rsi + 128]", // CS
        "push qword ptr [rsi + 120]", // RIP
        // Restore GPRs
        "mov r15, [rsi + 0]",
        "mov r14, [rsi + 8]",
        "mov r13, [rsi + 16]",
        "mov r12, [rsi + 24]",
        "mov r11, [rsi + 32]",
        "mov r10, [rsi + 40]",
        "mov r9,  [rsi + 48]",
        "mov r8,  [rsi + 56]",
        "mov rbp, [rsi + 64]",
        "mov rdi, [rsi + 72]",
        "mov rdx, [rsi + 88]",
        "mov rcx, [rsi + 96]",
        "mov rbx, [rsi + 104]",
        "mov rax, [rsi + 112]",
        "mov rsi, [rsi + 80]",
        "iretq",
    );
}

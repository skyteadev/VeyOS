pub mod context;
pub mod runtime;
pub use context::switch_context;

use crate::vcl::abi::{AbiTarget, SyscallArgs};
use crate::vcl::compat::linux::vcl_error_to_linux_errno;
use crate::vcl::dispatch::dispatch_syscall;

pub const IA32_EFER: u32 = 0xC000_0080;
pub const IA32_STAR: u32 = 0xC000_0081;
pub const IA32_LSTAR: u32 = 0xC000_0082;
pub const IA32_SFMASK: u32 = 0xC000_0084;
pub const IA32_KERNEL_GS_BASE: u32 = 0xC000_0102;

pub const EFER_SCE: u64 = 1 << 0; // System Call Enable
pub const EFER_NXE: u64 = 1 << 11; // No-Execute Enable

const _: () = {
    assert!(core::mem::offset_of!(crate::vcl::cpu_local::CpuExecutionState, kernel_rsp) == 24);
    assert!(
        core::mem::offset_of!(crate::vcl::cpu_local::CpuExecutionState, syscall_user_rsp) == 32
    );
    assert!(
        core::mem::offset_of!(
            crate::vcl::cpu_local::CpuExecutionState,
            syscall_user_rsp_ptr
        ) == 40
    );
};

/// Write to an x86 Model-Specific Register (MSR).
///
/// # Safety
/// Caller must ensure `msr` is a valid MSR index and `val` conforms to CPU specifications.
#[inline]
pub unsafe fn wrmsr(msr: u32, val: u64) {
    let low = val as u32;
    let high = (val >> 32) as u32;
    core::arch::asm!(
        "wrmsr",
        in("ecx") msr,
        in("eax") low,
        in("edx") high,
        options(nostack, preserves_flags)
    );
}

/// Read from an x86 Model-Specific Register (MSR).
///
/// # Safety
/// Caller must ensure `msr` is a valid MSR index.
#[inline]
pub unsafe fn rdmsr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    core::arch::asm!(
        "rdmsr",
        in("ecx") msr,
        out("eax") low,
        out("edx") high,
        options(nostack, preserves_flags)
    );
    ((high as u64) << 32) | (low as u64)
}

/// Publish the current VCL task's identity and entry stack as one local-CPU
/// update, then make the same stack the CPU's privilege-transition RSP0.
pub fn publish_current_task(pid: u64, tid: u64, stack_top: u64, user_rsp_ptr: *mut u64) {
    let cpu = crate::vcl::cpu_local::current();
    let cpu_index = crate::vcl::cpu_local::current_cpu_index();
    cpu.publish(pid, tid, stack_top, user_rsp_ptr as u64);
    assert!(unsafe { crate::gdt::set_kernel_stack_for_cpu(cpu_index, stack_top) });
    assert_eq!(
        unsafe { crate::gdt::kernel_stack_for_cpu(cpu_index) },
        Some(stack_top)
    );
}

/// Assembly entry trampoline for Ring 3 SYSCALL instructions.
///
/// # Safety
/// Invoked directly by the CPU upon executing `syscall` in Ring 3.
#[unsafe(naked)]
#[no_mangle]
pub unsafe extern "C" fn vcl_syscall_trampoline() {
    core::arch::naked_asm!(
        // On entry: RAX=syscall_nr, RDI=arg0, RSI=arg1, RDX=arg2,
        //           R10=arg3, R8=arg4, R9=arg5, RCX=user RIP, R11=user RFLAGS,
        //           RSP=user RSP.
        //
        // KERNEL_GS_BASE contains the current CPU-local block in user mode.
        // Preserve every GPR until RSP has switched to the owned kernel stack.
        "swapgs",
        "mov gs:[32], rsp",
        "mov rsp, gs:[24]",
        "push qword ptr gs:[32]",
        // 4. Preserve user RFLAGS and user RIP.
        "push r11",           // User RFLAGS (+112)
        "push rcx",           // User RIP (+104)

        // 5. Reload data segments with kernel data selector (0x10).
        "mov cx, 0x10",
        "mov ds, cx",
        "mov es, cx",

        // 6. Preserve all general-purpose registers on kernel stack.
        "push rbp",           // (+96)
        "push rbx",           // (+88)
        "push r12",           // (+80)
        "push r13",           // (+72)
        "push r14",           // (+64)
        "push r15",           // (+56)
        "push rdx",           // (+48)
        "push rsi",           // (+40)
        "push rdi",           // (+32)
        "push r10",           // (+24)
        "push r8",            // (+16)
        "push r9",            // (+8)
        "push rax",           // (+0) syscall_nr

        // 7. Store user RSP to per-thread scratch slot in TCB.
        "mov r12, gs:[40]",
        "test r12, r12",
        "jz 1f",
        "mov r13, [rsp + 120]",
        "mov [r12], r13",
        "1:",

        // 8. Prepare arguments for System V AMD64 ABI:
        // extern "C" fn vcl_syscall_entry_rust(
        //     rax: u64, rdi: u64, rsi: u64, rdx: u64, r10: u64, r8: u64, r9: u64
        // ) -> u64
        "mov rdi, [rsp]",         // 1st argument (syscall number) in RDI
        "mov rsi, [rsp + 32]",    // 2nd argument (arg0) in RSI
        "mov rdx, [rsp + 40]",    // 3rd argument (arg1) in RDX
        "mov rcx, [rsp + 48]",    // 4th argument (arg2) in RCX
        "mov r8,  [rsp + 24]",    // 5th argument (arg3) in R8
        "mov r9,  [rsp + 16]",    // 6th argument (arg4) in R9
        "sub rsp, 8", // Padding: stack must be 16-byte aligned before CALL.
        "push qword ptr [rsp + 16]", // original arg5 after padding

        "call {entry_rust}",
        "cli", // Keep final POP RSP/SYSRET atomic.

        "add rsp, 16",            // Clean up argument and alignment padding

        // 9. Clean up saved syscall_nr. Return value is in RAX.
        "add rsp, 8",

        // 10. Restore all general-purpose registers cleanly.
        "pop r9",
        "pop r8",
        "pop r10",
        "pop rdi",
        "pop rsi",
        "pop rdx",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "pop rcx",                // User RIP restored for SYSRETQ
        "pop r11",                // User RFLAGS restored for SYSRETQ

        // 11. Restore user RSP directly from kernel stack and return to Ring 3.
        "pop rsp",
        "swapgs",
        "sysretq",
        entry_rust = sym vcl_syscall_entry_rust,
    );
}

/// Central Rust entry point invoked by the assembly trampoline.
#[no_mangle]
pub extern "C" fn vcl_syscall_entry_rust(
    syscall_nr: u64,
    arg0: u64,
    arg1: u64,
    arg2: u64,
    arg3: u64,
    arg4: u64,
    arg5: u64,
) -> i64 {
    // User registers and stack are already saved; IRQ-safe subsystem locks
    // mask IF around critical sections. Long syscall execution is preemptible.
    unsafe {
        core::arch::asm!("sti", options(nomem, nostack));
    }
    let args = SyscallArgs::new(arg0, arg1, arg2, arg3, arg4, arg5);
    let target =
        crate::vcl::process::with_process(crate::vcl::process::get_current_pid(), |p| p.abi)
            .unwrap_or(AbiTarget::Linux);
    match dispatch_syscall(target, syscall_nr, args) {
        Ok(ret) => ret as i64,
        Err(err) => vcl_error_to_linux_errno(err),
    }
}

/// Initialize x86_64 SYSCALL/SYSRET MSRs and enable system call extensions.
pub fn init_syscall_entry() {
    unsafe {
        // 1. Enable System Call Extensions (SCE) in EFER
        let efer = rdmsr(IA32_EFER);
        wrmsr(IA32_EFER, efer | EFER_SCE | EFER_NXE);

        // 2. Configure MSR_STAR:
        // Bits 32..47: Kernel CS (0x08), Kernel SS is implicitly 0x10.
        // Bits 48..63: User CS Base (0x18), SYSRET loads SS=0x23, CS=0x2B.
        let star_val = (0x0018u64 << 48) | (0x0008u64 << 32);
        wrmsr(IA32_STAR, star_val);

        // 3. Configure MSR_LSTAR: Target RIP for SYSCALL instruction
        let lstar_val = vcl_syscall_trampoline as *const () as usize as u64;
        wrmsr(IA32_LSTAR, lstar_val);

        // 4. Configure MSR_SFMASK: Mask RFLAGS bits (IF, DF, TF, AC, NT)
        let sfmask_val = 0x0000_0000_0004_4700u64;
        wrmsr(IA32_SFMASK, sfmask_val);
    }

    crate::serial_write(b"[VCL] x86_64 syscall entry initialized\r\n");
}

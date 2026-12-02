//! Eager BSP extended state. Kernel target must remain soft-float and TLS-free.
use super::{rdmsr, wrmsr};
const IA32_GS_BASE: u32 = 0xC000_0101;
const IA32_KERNEL_GS_BASE: u32 = 0xC000_0102;
#[repr(C, align(16))]
pub struct RuntimeState {
    fx: [u8; 512],
    fs: u64,
    gs: u64,
}
impl RuntimeState {
    pub const fn new() -> Self {
        let mut fx = [0; 512];
        fx[0] = 0x7f;
        fx[1] = 3; // x87 control word 0x037f
        fx[24] = 0x80;
        fx[25] = 0x1f; // MXCSR 0x1f80
        Self { fx, fs: 0, gs: 0 }
    }
    pub unsafe fn save(&mut self) {
        core::arch::asm!("fxsave64 [{}]",in(reg) self.fx.as_mut_ptr(), options(nostack));
        self.fs = rdmsr(0xc0000100);
        let kernel_gs = crate::vcl::cpu_local::current_ptr();
        self.gs = if rdmsr(IA32_GS_BASE) == kernel_gs {
            rdmsr(IA32_KERNEL_GS_BASE)
        } else {
            rdmsr(IA32_GS_BASE)
        };
    }
    pub unsafe fn restore(&self) {
        core::arch::asm!("fxrstor64 [{}]",in(reg) self.fx.as_ptr(), options(nostack));
        wrmsr(0xc0000100, self.fs);
        // The default restore path establishes a kernel execution context.
        wrmsr(IA32_GS_BASE, crate::vcl::cpu_local::current_ptr());
        wrmsr(IA32_KERNEL_GS_BASE, self.gs);
    }

    pub unsafe fn restore_for_context(&self, user: bool) {
        core::arch::asm!("fxrstor64 [{}]",in(reg) self.fx.as_ptr(), options(nostack));
        wrmsr(0xc0000100, self.fs);
        let cpu_local = crate::vcl::cpu_local::current_ptr();
        if user {
            wrmsr(IA32_GS_BASE, self.gs);
            wrmsr(IA32_KERNEL_GS_BASE, cpu_local);
        } else {
            wrmsr(IA32_GS_BASE, cpu_local);
            wrmsr(IA32_KERNEL_GS_BASE, self.gs);
        }
    }
}
pub fn init() {
    unsafe {
        let d = crate::vcl::memory::protection::cpuid(1, 0).3;
        assert_eq!(
            d & ((1 << 0) | (1 << 24) | (1 << 25) | (1 << 26)),
            (1 << 0) | (1 << 24) | (1 << 25) | (1 << 26),
            "FPU/FXSAVE/SSE2 required"
        );
        let mut cr0: u64;
        let mut cr4: u64;
        core::arch::asm!("mov {}, cr0",out(reg) cr0);
        cr0 = (cr0 | (1 << 1) | (1 << 5)) & !((1 << 2) | (1 << 3));
        core::arch::asm!("mov cr0, {}",in(reg) cr0);
        core::arch::asm!("mov {}, cr4",out(reg) cr4);
        // No AVX/XSAVE or direct userspace FSGSBASE writes until supported.
        cr4 = (cr4 | (1 << 9) | (1 << 10)) & !((1 << 16) | (1 << 18));
        core::arch::asm!("mov cr4, {}",in(reg) cr4);
        RuntimeState::new().restore();
    }
    crate::serial_write(b"[RUNTIME] FXSAVE SSE2 TLS eager; AVX/FSGSBASE disabled\r\n");
}

/// Establish the kernel GS invariant and syscall MSRs on the executing CPU.
/// APs currently remain outside VCL scheduling; this only prepares entry state.
pub unsafe fn init_cpu_entry_state() {
    let local = crate::vcl::cpu_local::current_ptr();
    wrmsr(0xC000_0101, local);
    wrmsr(0xC000_0102, 0);
    super::init_syscall_entry();
}
/// IF is already clear; records remain live until off-stack retirement.
pub unsafe fn switch(prev: crate::vcl::thread::ThreadId, next: crate::vcl::thread::ThreadId) {
    crate::vcl::thread::with_thread_mut(prev, |t| t.runtime.save()).expect("live previous runtime");
    crate::vcl::thread::with_thread(next, |t| unsafe {
        t.runtime.restore_for_context(t.context.cs & 3 == 3)
    })
    .expect("live next runtime");
}

//! Hardware defenses: software isolation remains authoritative without these features.
use core::arch::asm;
pub(crate) fn cpuid(leaf: u32, sub: u32) -> (u32, u32, u32, u32) {
    // The intrinsic correctly preserves RBX without allowing an output alias
    // that is then overwritten by POP RBX under a different optimization mode.
    let r = core::arch::x86_64::__cpuid_count(leaf, sub);
    (r.eax, r.ebx, r.ecx, r.edx)
}

pub fn init() {
    assert!(
        cpuid(0x80000000, 0).0 >= 0x80000001 && cpuid(0x80000001, 0).3 & (1 << 20) != 0,
        "NX is required for userspace"
    );
    let features = if cpuid(0, 0).0 >= 7 { cpuid(7, 0).1 } else { 0 };
    unsafe {
        let mut cr0: u64;
        let mut cr4: u64;
        asm!("mov {}, cr0",out(reg) cr0);
        cr0 |= 1 << 16;
        asm!("mov cr0, {}",in(reg) cr0);
        asm!("mov {}, cr4",out(reg) cr4);
        assert_eq!(cr4 & (1 << 12), 0, "five-level paging unsupported");
        cr4 &= !(1 << 17); // No PCID: switching an inactive root flushes its user TLB.
        if features & (1 << 7) != 0 {
            cr4 |= 1 << 20;
        }
        if features & (1 << 20) != 0 {
            cr4 |= 1 << 21;
        }
        // No CPL0 user-VA dereferences remain. Copies use checked supervisor aliases.
        asm!("mov cr4, {}",in(reg) cr4);
    }
    crate::serial_write(b"[ISOLATION] WP=1 NX=1 SMEP=");
    crate::serial_dec(((features >> 7) & 1) as u64);
    crate::serial_write(b" SMAP=");
    crate::serial_dec(((features >> 20) & 1) as u64);
    crate::serial_write(b"\r\n");
}

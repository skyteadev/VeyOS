//! Local APIC (Advanced Programmable Interrupt Controller) Driver.
//!
//! Provides memory-mapped configuration for the CPU's local interrupt controller,
//! including spurious vector setup, EOI signaling, and LAPIC periodic/one-shot timers.

use crate::vdba::error::{VdbaError, VdbaResult};

// Standard Local APIC Register Offsets
pub const LAPIC_REG_ID: usize = 0x0020;
pub const LAPIC_REG_VERSION: usize = 0x0030;
pub const LAPIC_REG_TPR: usize = 0x0080;
pub const LAPIC_REG_EOI: usize = 0x00B0;
pub const LAPIC_REG_LDR: usize = 0x00D0;
pub const LAPIC_REG_DFR: usize = 0x00E0;
pub const LAPIC_REG_SVR: usize = 0x00F0;
pub const LAPIC_REG_ESR: usize = 0x0280;
pub const LAPIC_REG_LVT_TIMER: usize = 0x0320;
pub const LAPIC_REG_LVT_THERMAL: usize = 0x0330;
pub const LAPIC_REG_LVT_PERF: usize = 0x0340;
pub const LAPIC_REG_LVT_LINT0: usize = 0x0350;
pub const LAPIC_REG_LVT_LINT1: usize = 0x0360;
pub const LAPIC_REG_LVT_ERROR: usize = 0x0370;
pub const LAPIC_REG_TIMER_INIT: usize = 0x0380;
pub const LAPIC_REG_TIMER_CURR: usize = 0x0390;
pub const LAPIC_REG_TIMER_DIV: usize = 0x03E0;
pub const LAPIC_REG_ICR_LOW: usize = 0x0300;
pub const LAPIC_REG_ICR_HIGH: usize = 0x0310;
pub const LAPIC_RESCHEDULE_VECTOR: u8 = 0x43;
pub const LAPIC_KERNEL_TIMER_VECTOR: u8 = 0x42;

// LAPIC Spurious Vector & Configuration Flags
pub const LAPIC_SPURIOUS_VECTOR: u8 = 0xFF;
pub const LAPIC_SVR_ENABLE: u32 = 0x0100;
pub const LAPIC_LVT_MASK: u32 = 0x0001_0000;
pub const LAPIC_TIMER_PERIODIC: u32 = 0x0002_0000;

static mut LAPIC_BASE_VIRT: usize = 0;
static mut LAPIC_INITIALIZED: bool = false;

/// Read a 32-bit register from the Local APIC MMIO region.
#[inline]
pub fn read_reg(offset: usize) -> u32 {
    unsafe {
        if LAPIC_BASE_VIRT == 0 {
            return 0;
        }
        let ptr = (LAPIC_BASE_VIRT + offset) as *const u32;
        core::ptr::read_volatile(ptr)
    }
}

/// Write a 32-bit register in the Local APIC MMIO region.
#[inline]
pub fn write_reg(offset: usize, value: u32) {
    unsafe {
        if LAPIC_BASE_VIRT != 0 {
            let ptr = (LAPIC_BASE_VIRT + offset) as *mut u32;
            core::ptr::write_volatile(ptr, value);
        }
    }
}

/// Send End-of-Interrupt (EOI) to the Local APIC.
#[inline]
pub fn send_eoi() {
    write_reg(LAPIC_REG_EOI, 0);
}

/// Returns the Local APIC ID of the executing CPU core.
pub fn get_id() -> u8 {
    ((read_reg(LAPIC_REG_ID) >> 24) & 0xFF) as u8
}

/// Returns the Local APIC version.
pub fn get_version() -> u8 {
    (read_reg(LAPIC_REG_VERSION) & 0xFF) as u8
}

/// Returns true if the Local APIC driver has been initialized.
pub fn is_initialized() -> bool {
    unsafe { LAPIC_INITIALIZED }
}

/// Initialize and enable the Local APIC on the current CPU core.
pub fn init(base_physical: u64) -> VdbaResult<()> {
    if base_physical == 0 || base_physical > 0xFFFF_FFFF_FFFF {
        return Err(VdbaError::InvalidParameter);
    }

    unsafe {
        LAPIC_BASE_VIRT = base_physical as usize;
    }

    // 1. Clear Task Priority Register to accept all interrupt priorities
    write_reg(LAPIC_REG_TPR, 0);

    // 2. Configure Flat Delivery Model in DFR
    write_reg(LAPIC_REG_DFR, 0xFFFF_FFFF);

    // 3. Configure Logical Destination Register (LDR)
    let current_ldr = read_reg(LAPIC_REG_LDR) & 0x00FF_FFFF;
    write_reg(LAPIC_REG_LDR, current_ldr | (1 << 24));

    // 4. Clear and Reset Error Status Register (requires double write)
    write_reg(LAPIC_REG_ESR, 0);
    write_reg(LAPIC_REG_ESR, 0);

    // 5. Mask LINT0 and LINT1 lines to avoid spurious PIC/NMI legacy interference
    write_reg(LAPIC_REG_LVT_LINT0, LAPIC_LVT_MASK);
    write_reg(LAPIC_REG_LVT_LINT1, LAPIC_LVT_MASK);

    // 6. Mask Thermal and Performance counters
    write_reg(LAPIC_REG_LVT_THERMAL, LAPIC_LVT_MASK);
    write_reg(LAPIC_REG_LVT_PERF, LAPIC_LVT_MASK);

    // 7. Configure Error Interrupt vector (0xFE)
    write_reg(LAPIC_REG_LVT_ERROR, 0xFE);

    // 8. Enable Local APIC and assign Spurious Interrupt Vector
    write_reg(
        LAPIC_REG_SVR,
        LAPIC_SVR_ENABLE | (LAPIC_SPURIOUS_VECTOR as u32),
    );

    // Send an initial EOI to clear any pending state
    send_eoi();

    unsafe {
        LAPIC_INITIALIZED = true;
    }

    Ok(())
}

/// Enable the executing AP's xAPIC MSR and local spurious-vector state without
/// touching the BSP driver's shared timer/initialization globals.
pub unsafe fn init_ap_local(base_physical: u64) -> bool {
    if base_physical == 0 || base_physical > 0xFFFF_F000 || (base_physical & 0xFFF) != 0 {
        return false;
    }
    let features = core::arch::x86_64::__cpuid(1);
    if features.edx & (1 << 9) == 0 {
        return false;
    }
    let mut low: u32;
    let mut high: u32;
    unsafe {
        core::arch::asm!("rdmsr", in("ecx") 0x1Bu32, out("eax") low, out("edx") high, options(nostack));
    }
    let mut base = ((high as u64) << 32) | low as u64;
    if base & (1 << 10) != 0 {
        // x2APIC is deliberately unsupported in M19.0.
        return false;
    }
    base = (base & !0x0000_0000_FFFF_F000) | base_physical | (1 << 11);
    low = base as u32;
    high = (base >> 32) as u32;
    unsafe {
        core::arch::asm!("wrmsr", in("ecx") 0x1Bu32, in("eax") low, in("edx") high, options(nostack));
    }
    let lapic = base_physical as *mut u32;
    unsafe {
        core::ptr::write_volatile(lapic.add(LAPIC_REG_TPR / 4), 0);
        core::ptr::write_volatile(lapic.add(LAPIC_REG_LVT_TIMER / 4), LAPIC_LVT_MASK);
        core::ptr::write_volatile(lapic.add(LAPIC_REG_LVT_LINT0 / 4), LAPIC_LVT_MASK);
        core::ptr::write_volatile(lapic.add(LAPIC_REG_LVT_LINT1 / 4), LAPIC_LVT_MASK);
        core::ptr::write_volatile(
            lapic.add(LAPIC_REG_SVR / 4),
            LAPIC_SVR_ENABLE | LAPIC_SPURIOUS_VECTOR as u32,
        );
        core::ptr::write_volatile(lapic.add(LAPIC_REG_EOI / 4), 0);
    }
    true
}

/// Send the bounded xAPIC INIT/deassert/two-SIPI sequence to one AP.
/// Returns false on delivery-status timeout; only the BSP calls this.
pub fn start_ap(apic_id: u8, startup_vector: u8) -> bool {
    if !is_initialized() || startup_vector == 0 {
        return false;
    }
    write_reg(LAPIC_REG_ICR_HIGH, (apic_id as u32) << 24);
    write_reg(LAPIC_REG_ICR_LOW, 0x0000_C500); // INIT, level-triggered, assert.
    if !wait_icr_idle() {
        return false;
    }
    bounded_delay_ns(10_000_000);
    write_reg(LAPIC_REG_ICR_LOW, 0x0000_8500); // INIT deassert.
    if !wait_icr_idle() {
        return false;
    }
    bounded_delay_ns(200_000);
    for _ in 0..2 {
        write_reg(LAPIC_REG_ICR_HIGH, (apic_id as u32) << 24);
        write_reg(LAPIC_REG_ICR_LOW, 0x0000_0600 | startup_vector as u32);
        if !wait_icr_idle() {
            return false;
        }
        bounded_delay_ns(200_000);
    }
    true
}

/// Send one fixed-delivery reschedule IPI to an xAPIC destination.
/// The caller must use an APIC ID already validated by MADT and supported by
/// the xAPIC 8-bit destination field. Delivery is bounded and never waits on
/// the receiving CPU.
pub fn send_reschedule_ipi(apic_id: u8) -> bool {
    if !is_initialized() {
        return false;
    }
    write_reg(LAPIC_REG_ICR_HIGH, (apic_id as u32) << 24);
    write_reg(LAPIC_REG_ICR_LOW, LAPIC_RESCHEDULE_VECTOR as u32);
    wait_icr_idle()
}

/// Arm the current CPU's calibrated periodic kernel-task timer on a private
/// vector. The BSP's existing VCL timer remains on vector 0x40.
pub unsafe fn start_local_kernel_timer(base_physical: u64, vector: u8, initial_count: u32) -> bool {
    if base_physical == 0
        || base_physical > 0xFFFF_F000
        || base_physical & 0xFFF != 0
        || vector < 0x20
        || initial_count == 0
    {
        return false;
    }
    let lapic = base_physical as *mut u32;
    unsafe {
        core::ptr::write_volatile(lapic.add(LAPIC_REG_TIMER_DIV / 4), 0x03); // divide by 16
        core::ptr::write_volatile(
            lapic.add(LAPIC_REG_LVT_TIMER / 4),
            vector as u32 | LAPIC_TIMER_PERIODIC,
        );
        core::ptr::write_volatile(lapic.add(LAPIC_REG_TIMER_INIT / 4), initial_count);
    }
    true
}

fn wait_icr_idle() -> bool {
    for _ in 0..1_000_000 {
        if read_reg(LAPIC_REG_ICR_LOW) & (1 << 12) == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn bounded_delay_ns(nanoseconds: u64) {
    let frequency = crate::vdba::timer::tsc_frequency_hz();
    if frequency == 0 {
        for _ in 0..5_000_000 {
            core::hint::spin_loop();
        }
        return;
    }
    let ticks = ((frequency as u128 * nanoseconds as u128) / 1_000_000_000) as u64;
    let start = crate::vdba::timer::tsc::read_tsc();
    let mut guard = 0usize;
    while crate::vdba::timer::tsc::read_tsc().wrapping_sub(start) < ticks && guard < 50_000_000 {
        core::hint::spin_loop();
        guard += 1;
    }
}

/// Configure and start the Local APIC hardware timer in periodic mode.
///
/// `divide_by` can be 1, 2, 4, 8, 16, 32, 64, or 128.
pub fn start_periodic_timer(vector: u8, initial_count: u32, divide_by: u8) -> VdbaResult<()> {
    if !is_initialized() {
        return Err(VdbaError::DeviceFault);
    }
    if vector < 0x20 {
        return Err(VdbaError::InvalidParameter); // Never route onto CPU exceptions
    }

    let div_val = match divide_by {
        1 => 0x0B,
        2 => 0x00,
        4 => 0x01,
        8 => 0x02,
        16 => 0x03,
        32 => 0x08,
        64 => 0x09,
        128 => 0x0A,
        _ => return Err(VdbaError::InvalidParameter),
    };

    // 1. Set Timer Divide Configuration
    write_reg(LAPIC_REG_TIMER_DIV, div_val);

    // 2. Set LVT Timer with Periodic mode and designated vector
    write_reg(LAPIC_REG_LVT_TIMER, (vector as u32) | LAPIC_TIMER_PERIODIC);

    // 3. Set Initial Count Register to arm the timer
    write_reg(LAPIC_REG_TIMER_INIT, initial_count);

    Ok(())
}

/// Stop the Local APIC timer.
pub fn stop_timer() {
    write_reg(LAPIC_REG_LVT_TIMER, LAPIC_LVT_MASK);
    write_reg(LAPIC_REG_TIMER_INIT, 0);
}

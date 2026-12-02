//! Periodic Kernel Tick Subsystem.
//!
//! Provides deterministic 1000 Hz (1 ms) periodic tick generation via the Local APIC
//! timer, global uptime accounting, and foundational infrastructure for preemptive scheduling.

use crate::vdba::error::{VdbaError, VdbaResult};
use crate::vdba::timer::lapic::{calibrate_frequency, configure_periodic, LAPIC_TIMER_VECTOR};
use crate::vdba::timer::sleep_ms;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const DEFAULT_TICK_FREQUENCY_HZ: u64 = 1000;
pub const DEFAULT_DIVIDE_BY: u8 = 16;

/// Global atomic tick counter representing elapsed ticks since system start.
/// Note: On SMP configurations, this serves as the global reference tick counter.
static GLOBAL_TICKS: AtomicU64 = AtomicU64::new(0);
static TICK_FREQUENCY_HZ: AtomicU64 = AtomicU64::new(DEFAULT_TICK_FREQUENCY_HZ);
static TICK_INITIALIZED: AtomicBool = AtomicBool::new(false);

/// Read the total number of elapsed kernel ticks since boot.
#[inline]
pub fn tick_count() -> u64 {
    GLOBAL_TICKS.load(Ordering::Relaxed)
}

/// Read the configured tick frequency in Hertz.
#[inline]
pub fn tick_frequency_hz() -> u64 {
    TICK_FREQUENCY_HZ.load(Ordering::Relaxed)
}

/// Returns the system uptime in milliseconds derived from kernel ticks.
#[inline]
pub fn uptime_ms() -> u64 {
    let freq = tick_frequency_hz();
    if freq == 0 {
        return 0;
    }
    (tick_count().saturating_mul(1000)) / freq
}

/// Returns the system uptime in nanoseconds derived from kernel ticks.
#[inline]
pub fn uptime_ns() -> u64 {
    let freq = tick_frequency_hz();
    if freq == 0 {
        return 0;
    }
    ((tick_count() as u128 * 1_000_000_000) / (freq as u128)) as u64
}

/// Invoked from the Vector 0x40 Interrupt Service Routine on every timer tick.
///
/// # Safety
/// Must remain lightweight, non-blocking, and free of memory allocations.
#[inline]
pub fn on_tick() {
    GLOBAL_TICKS.fetch_add(1, Ordering::Relaxed);
    crate::vcl::scheduler::on_timer_tick();
}

/// Invoked with the active CPU interrupt frame on every timer tick.
#[inline]
pub fn on_tick_frame(frame: &mut crate::vcl::thread::InterruptFrame) {
    GLOBAL_TICKS.fetch_add(1, Ordering::Relaxed);
    crate::vcl::scheduler::on_timer_tick_frame(frame);
}

/// Returns true if the periodic tick subsystem is active.
pub fn is_initialized() -> bool {
    TICK_INITIALIZED.load(Ordering::Relaxed)
}

/// Initialize the 1000 Hz periodic kernel tick using calibrated LAPIC timer.
pub fn init() -> VdbaResult<()> {
    if is_initialized() {
        return Ok(());
    }

    crate::serial_write(b"[VDBA:TICK] Configuring periodic kernel tick: 1000 Hz\r\n");

    // 1. Calibrate LAPIC timer tick rate against the authoritative clocksource
    let timer_freq_hz = calibrate_frequency(DEFAULT_DIVIDE_BY)?;

    // 2. Compute Initial Count for 1000 Hz (1 ms interval)
    let initial_count = (timer_freq_hz / DEFAULT_TICK_FREQUENCY_HZ) as u32;
    if initial_count == 0 {
        return Err(VdbaError::InvalidParameter);
    }

    // 3. Configure and arm the LAPIC timer in periodic mode
    configure_periodic(LAPIC_TIMER_VECTOR, initial_count, DEFAULT_DIVIDE_BY)?;

    // 4. Ensure CPU interrupts are enabled to receive ticks
    unsafe {
        core::arch::asm!("sti", options(nostack, preserves_flags));
    }

    crate::serial_write(b"[VDBA:TICK] LAPIC timer armed: vector=0x40 interval=1000 us\r\n");

    // 5. Perform runtime consistency validation over a ~10 ms window
    let t0_ticks = tick_count();
    let _ = sleep_ms(10);
    let t1_ticks = tick_count();
    let actual_ticks = t1_ticks.saturating_sub(t0_ticks);

    crate::serial_write(b"[VDBA:TICK] Tick validation: expected=10 actual=");
    crate::serial_dec(actual_ticks);
    crate::serial_write(b"\r\n");

    TICK_FREQUENCY_HZ.store(DEFAULT_TICK_FREQUENCY_HZ, Ordering::Relaxed);
    TICK_INITIALIZED.store(true, Ordering::Relaxed);

    crate::serial_write(b"[VDBA:TICK] Kernel tick initialized successfully\r\n");

    Ok(())
}

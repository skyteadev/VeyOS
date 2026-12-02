//! Local APIC Timer Hardware Driver and Calibration.
//!
//! Provides configuration for the Local APIC Timer, divide ratio encoding,
//! one-shot/periodic modes, and calibration against authoritative VDBA clocksources.

use crate::vdba::error::{VdbaError, VdbaResult};
use crate::vdba::interrupts::lapic::{
    read_reg, write_reg, LAPIC_REG_LVT_TIMER, LAPIC_REG_TIMER_CURR, LAPIC_REG_TIMER_DIV,
    LAPIC_REG_TIMER_INIT,
};
use crate::vdba::timer::now_ns;
use core::sync::atomic::{AtomicU64, Ordering};

// LAPIC Timer Configuration Constants
pub const LAPIC_TIMER_VECTOR: u8 = 0x40;
pub const LAPIC_LVT_MASK: u32 = 0x0001_0000;
pub const LAPIC_TIMER_PERIODIC: u32 = 0x0002_0000;
pub const LAPIC_TIMER_ONE_SHOT: u32 = 0x0000_0000;
static CALIBRATED_TIMER_HZ: AtomicU64 = AtomicU64::new(0);

pub fn calibrated_frequency_hz() -> u64 {
    CALIBRATED_TIMER_HZ.load(Ordering::Acquire)
}

/// Map divide ratio to LAPIC Timer Divide Configuration Register value.
pub const fn divide_by_to_reg(divide_by: u8) -> Option<u32> {
    match divide_by {
        1 => Some(0x0B),
        2 => Some(0x00),
        4 => Some(0x01),
        8 => Some(0x02),
        16 => Some(0x03),
        32 => Some(0x08),
        64 => Some(0x09),
        128 => Some(0x0A),
        _ => None,
    }
}

/// Read the current down-counter value from the LAPIC timer.
#[inline]
pub fn read_current_count() -> u32 {
    read_reg(LAPIC_REG_TIMER_CURR)
}

/// Set the LAPIC Timer Initial Count register.
#[inline]
pub fn set_initial_count(count: u32) {
    write_reg(LAPIC_REG_TIMER_INIT, count);
}

/// Set the LAPIC Timer Divide Configuration register.
pub fn set_divide_value(divide_by: u8) -> VdbaResult<()> {
    let reg_val = divide_by_to_reg(divide_by).ok_or(VdbaError::InvalidParameter)?;
    write_reg(LAPIC_REG_TIMER_DIV, reg_val);
    Ok(())
}

/// Mask and stop the LAPIC timer.
pub fn stop() {
    write_reg(LAPIC_REG_LVT_TIMER, LAPIC_LVT_MASK);
    write_reg(LAPIC_REG_TIMER_INIT, 0);
}

/// Configure the LAPIC timer in periodic mode with designated vector and divide ratio.
pub fn configure_periodic(vector: u8, initial_count: u32, divide_by: u8) -> VdbaResult<()> {
    if vector < 0x20 {
        return Err(VdbaError::InvalidParameter);
    }
    set_divide_value(divide_by)?;
    write_reg(LAPIC_REG_LVT_TIMER, (vector as u32) | LAPIC_TIMER_PERIODIC);
    set_initial_count(initial_count);
    Ok(())
}

/// Configure the LAPIC timer in one-shot mode with designated vector and divide ratio.
pub fn configure_one_shot(vector: u8, initial_count: u32, divide_by: u8) -> VdbaResult<()> {
    if vector < 0x20 {
        return Err(VdbaError::InvalidParameter);
    }
    set_divide_value(divide_by)?;
    write_reg(LAPIC_REG_LVT_TIMER, (vector as u32) | LAPIC_TIMER_ONE_SHOT);
    set_initial_count(initial_count);
    Ok(())
}

/// Calibrate the LAPIC Timer frequency (ticks per second at given divide ratio)
/// against the authoritative VDBA clocksource over a 10 ms interval.
pub fn calibrate_frequency(divide_by: u8) -> VdbaResult<u64> {
    crate::serial_write(b"[VDBA:LAPIC] Calibrating LAPIC timer...\r\n");

    // 1. Mask timer and configure divide ratio
    stop();
    set_divide_value(divide_by)?;

    // 2. Set LVT Timer as masked one-shot so no interrupts fire during calibration
    write_reg(LAPIC_REG_LVT_TIMER, LAPIC_LVT_MASK | LAPIC_TIMER_ONE_SHOT);

    // 3. Load maximum count into Initial Count Register
    const CALIBRATION_INIT_COUNT: u32 = 0xFFFF_FFFF;
    set_initial_count(CALIBRATION_INIT_COUNT);

    // 4. Sample authoritative clocksource
    let t0_ns = now_ns();

    // 5. Spin-wait for a 10 ms interval (10,000,000 ns)
    const CALIBRATION_INTERVAL_NS: u64 = 10_000_000;
    while now_ns().saturating_sub(t0_ns) < CALIBRATION_INTERVAL_NS {
        core::hint::spin_loop();
    }

    // 6. Read elapsed state
    let curr_count = read_current_count();
    let t1_ns = now_ns();

    // 7. Disarm timer
    stop();

    let elapsed_ticks = CALIBRATION_INIT_COUNT.saturating_sub(curr_count) as u64;
    let actual_ns = t1_ns.saturating_sub(t0_ns);

    if elapsed_ticks == 0 || actual_ns == 0 {
        crate::serial_write(b"[VDBA:LAPIC:WARN] Calibration failed: timer did not advance\r\n");
        return Err(VdbaError::DeviceFault);
    }

    // Frequency = (elapsed_ticks * 1,000,000,000) / actual_ns
    let timer_freq_hz = ((elapsed_ticks as u128 * 1_000_000_000) / (actual_ns as u128)) as u64;

    // Sanity bounds: 10 kHz to 10 GHz
    if !(10_000..=10_000_000_000).contains(&timer_freq_hz) {
        crate::serial_write(b"[VDBA:LAPIC:WARN] Calibration frequency out of sane bounds: ");
        crate::serial_dec(timer_freq_hz);
        crate::serial_write(b" Hz\r\n");
        return Err(VdbaError::DeviceFault);
    }

    crate::serial_write(b"[VDBA:LAPIC] Timer frequency: ");
    crate::serial_dec(timer_freq_hz);
    crate::serial_write(b" Hz (divide=");
    crate::serial_dec(divide_by as u64);
    crate::serial_write(b")\r\n");

    CALIBRATED_TIMER_HZ.store(timer_freq_hz, Ordering::Release);
    Ok(timer_freq_hz)
}

//! VDBA Timer Subsystem and High-Resolution Clocksource Framework.
//!
//! Provides monotonic timekeeping (nanoseconds, microseconds, milliseconds),
//! authoritative clocksource abstractions, selection and registry, and
//! calibrated delay functions.

pub mod hpet;
pub mod lapic;
pub mod tick;
pub mod tsc;

pub use hpet::{
    frequency_hz as hpet_frequency_hz, is_initialized as hpet_is_initialized,
    read_counter as hpet_read_counter, ticks_to_ns as hpet_ticks_to_ns, HpetDevice,
};
pub use lapic::{
    calibrate_frequency as lapic_timer_calibrate, configure_periodic as lapic_configure_periodic,
    divide_by_to_reg, read_current_count as lapic_read_current_count, stop as lapic_timer_stop,
    LAPIC_TIMER_VECTOR,
};
pub use tick::{
    is_initialized as tick_is_initialized, on_tick, tick_count, tick_frequency_hz, uptime_ms,
    uptime_ns, DEFAULT_TICK_FREQUENCY_HZ,
};
pub use tsc::{
    frequency_hz as tsc_frequency_hz, is_initialized as tsc_is_initialized,
    read_counter as tsc_read_counter, ticks_to_ns as tsc_ticks_to_ns, TscDevice,
};

use crate::vdba::acpi::get_system_info;
use crate::vdba::error::{VdbaError, VdbaResult};

/// Trait implemented by authoritative hardware clocksources (HPET, TSC, APIC timer).
pub trait Clocksource {
    /// Human-readable identifier of the clocksource.
    fn name(&self) -> &'static str;

    /// Read raw monotonic counter value.
    fn read_counter(&self) -> u64;

    /// Counter operational frequency in Hertz.
    fn frequency_hz(&self) -> u64;

    /// Convert raw counter ticks to elapsed nanoseconds.
    fn counter_to_ns(&self, ticks: u64) -> u64;

    /// Returns true if the clocksource is guaranteed monotonic.
    fn is_monotonic(&self) -> bool;
}

/// Identifiers for supported hardware clocksources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClocksourceKind {
    Hpet,
    Tsc,
}

/// Registered Clocksource Metadata.
#[derive(Debug, Clone, Copy)]
pub struct ClocksourceInfo {
    pub kind: ClocksourceKind,
    pub name: &'static str,
    pub frequency_hz: u64,
    pub monotonic: bool,
}

pub const MAX_CLOCKSOURCES: usize = 4;
static mut REGISTERED_SOURCES: [Option<ClocksourceInfo>; MAX_CLOCKSOURCES] =
    [None; MAX_CLOCKSOURCES];
static mut REGISTERED_COUNT: usize = 0;
static mut SELECTED_CLOCKSOURCE: Option<ClocksourceKind> = None;
static mut TIMER_INITIALIZED: bool = false;

/// Register a clocksource in the static registry.
pub fn register_clocksource(info: ClocksourceInfo) -> VdbaResult<()> {
    unsafe {
        if REGISTERED_COUNT >= MAX_CLOCKSOURCES {
            return Err(VdbaError::RegistryFull);
        }
        REGISTERED_SOURCES[REGISTERED_COUNT] = Some(info);
        REGISTERED_COUNT += 1;
        Ok(())
    }
}

/// Select the active authoritative clocksource.
pub fn select_clocksource(kind: ClocksourceKind) {
    unsafe {
        SELECTED_CLOCKSOURCE = Some(kind);
    }
}

/// Get the currently active clocksource kind.
pub fn get_selected_clocksource() -> Option<ClocksourceKind> {
    unsafe { SELECTED_CLOCKSOURCE }
}

/// Returns true if the VDBA Timer and Clocksource subsystem is initialized.
pub fn is_initialized() -> bool {
    unsafe { TIMER_INITIALIZED }
}

/// Retrieve the name of the active clocksource.
pub fn active_clocksource_name() -> &'static str {
    match get_selected_clocksource() {
        Some(ClocksourceKind::Tsc) => "TSC",
        Some(ClocksourceKind::Hpet) => "HPET",
        None => "None",
    }
}

/// Retrieve the frequency in Hz of the active clocksource.
pub fn active_clocksource_frequency_hz() -> u64 {
    match get_selected_clocksource() {
        Some(ClocksourceKind::Tsc) => tsc::frequency_hz(),
        Some(ClocksourceKind::Hpet) => hpet::frequency_hz(),
        None => 0,
    }
}

/// Read current monotonic time in nanoseconds since boot using the selected clocksource.
#[inline]
pub fn now_ns() -> u64 {
    match get_selected_clocksource() {
        Some(ClocksourceKind::Tsc) => {
            if let Some(tsc) = tsc::get_instance() {
                tsc.ticks_to_ns(tsc.read_counter())
            } else if let Some(hpet) = hpet::get_instance() {
                hpet.ticks_to_ns(hpet.read_counter())
            } else {
                0
            }
        }
        Some(ClocksourceKind::Hpet) => {
            if let Some(hpet) = hpet::get_instance() {
                hpet.ticks_to_ns(hpet.read_counter())
            } else {
                0
            }
        }
        None => {
            if let Some(hpet) = hpet::get_instance() {
                hpet.ticks_to_ns(hpet.read_counter())
            } else {
                0
            }
        }
    }
}

/// Read current monotonic time in microseconds since boot.
#[inline]
pub fn now_us() -> u64 {
    now_ns() / 1_000
}

/// Read current monotonic time in milliseconds since boot.
#[inline]
pub fn now_ms() -> u64 {
    now_ns() / 1_000_000
}

/// Delay execution for the specified duration in nanoseconds using high-precision counter polling.
pub fn sleep_ns(ns: u64) -> VdbaResult<()> {
    if !is_initialized() {
        return Err(VdbaError::DeviceFault);
    }
    let start = now_ns();
    while now_ns().saturating_sub(start) < ns {
        core::hint::spin_loop();
    }
    Ok(())
}

/// Delay execution for the specified duration in microseconds.
pub fn sleep_us(us: u64) -> VdbaResult<()> {
    sleep_ns(us.saturating_mul(1_000))
}

/// Delay execution for the specified duration in milliseconds.
pub fn sleep_ms(ms: u64) -> VdbaResult<()> {
    sleep_ns(ms.saturating_mul(1_000_000))
}

/// Initialize the VDBA Timer Subsystem and discover authoritative hardware clocksources.
pub fn init() -> VdbaResult<()> {
    if is_initialized() {
        return Ok(());
    }

    crate::serial_write(b"[VDBA:TIMER] Initializing High-Precision Timer Subsystem...\r\n");

    // 1. Run pure unit tests
    run_timer_selftests();

    // 2. Discover HPET base address from ACPI table
    let hpet_phys = match get_system_info().and_then(|info| info.hpet) {
        Some(hpet_info) => hpet_info.address,
        None => {
            crate::serial_write(
                b"[VDBA:TIMER:WARN] No ACPI HPET table found, using default 0xFED00000\r\n",
            );
            0xFED0_0000
        }
    };

    // 3. Initialize HPET hardware driver
    hpet::init(hpet_phys)?;

    let hpet_freq = hpet_frequency_hz();
    register_clocksource(ClocksourceInfo {
        kind: ClocksourceKind::Hpet,
        name: "HPET",
        frequency_hz: hpet_freq,
        monotonic: true,
    })?;

    crate::serial_write(b"[VDBA:TIMER] Clocksource registered: HPET @ ");
    crate::serial_dec(hpet_freq / 1_000_000);
    crate::serial_write(b" MHz\r\n");

    // Default to HPET initially
    select_clocksource(ClocksourceKind::Hpet);

    // 4. Initialize and calibrate TSC against HPET
    let tsc_res = tsc::init();
    if let Ok(tsc_dev) = tsc_res {
        let tsc_freq = tsc_dev.frequency_hz;
        register_clocksource(ClocksourceInfo {
            kind: ClocksourceKind::Tsc,
            name: if tsc_dev.invariant {
                "TSC (invariant)"
            } else {
                "TSC"
            },
            frequency_hz: tsc_freq,
            monotonic: tsc_dev.invariant,
        })?;

        crate::serial_write(b"[VDBA:TIMER] Clocksource registered: TSC @ ");
        crate::serial_dec(tsc_freq / 1_000_000_000);
        crate::serial_write(b".");
        let remainder_mhz = (tsc_freq % 1_000_000_000) / 1_000_000;
        if remainder_mhz < 100 {
            crate::serial_write(b"0");
        }
        if remainder_mhz < 10 {
            crate::serial_write(b"0");
        }
        crate::serial_dec(remainder_mhz);
        crate::serial_write(b" GHz\r\n");

        // Prefer invariant TSC as the authoritative primary clocksource
        if tsc_dev.invariant {
            select_clocksource(ClocksourceKind::Tsc);
            crate::serial_write(b"[VDBA:TIMER] Selected clocksource: TSC (invariant)\r\n");
        } else {
            crate::serial_write(b"[VDBA:TIMER] Selected clocksource: HPET\r\n");
        }
    } else {
        crate::serial_write(b"[VDBA:TIMER] Selected clocksource: HPET\r\n");
    }

    unsafe {
        TIMER_INITIALIZED = true;
    }

    // 5. Initialize calibrated 1000 Hz periodic kernel tick
    tick::init()?;

    // 6. Verify delay timing smoke test (50 us calibrated delay)
    let t0 = now_ns();
    sleep_us(50)?;
    let elapsed = now_ns().saturating_sub(t0);

    crate::serial_write(b"[VDBA:TIMER] 50 us sleep test completed: elapsed=");
    crate::serial_dec(elapsed / 1000);
    crate::serial_write(b" us\r\n");

    Ok(())
}

/// Hardware-independent self-tests verifying clock calculations, precision conversions, and overflow safety.
pub fn run_timer_selftests() {
    crate::serial_write(b"[VDBA:TIMER] Running hardware-independent self-tests...\r\n");

    // 1. HPET: Period to frequency calculation: 10,000,000 fs (10 ns) -> 100,000,000 Hz (100 MHz)
    let freq_100mhz = hpet::period_to_freq_hz(10_000_000);
    assert_eq!(freq_100mhz, 100_000_000);

    // 2. HPET: Ticks to nanoseconds conversion: 100 ticks @ 10,000,000 fs = 1,000 ns = 1 us
    let ns_1us = hpet::ticks_to_ns(100, 10_000_000);
    assert_eq!(ns_1us, 1_000);

    // 3. HPET: 14.31818 MHz crystal oscillator period (~69,841,279 fs)
    let period_14mhz = 69_841_279u32;
    let freq_14mhz = hpet::period_to_freq_hz(period_14mhz);
    assert_eq!(freq_14mhz, 14_318_179);

    // 14,318,179 ticks in 1 second should convert to ~1,000,000,000 ns
    let ns_1sec = hpet::ticks_to_ns(14_318_179, period_14mhz);
    assert!((ns_1sec as i64 - 1_000_000_000i64).abs() < 100);

    // 4. HPET: Large tick overflow resistance test: 2^40 ticks (1,099,511,627,776 ticks)
    let large_ticks = 1u64 << 40;
    let large_ns = hpet::ticks_to_ns(large_ticks, 10_000_000);
    assert_eq!(large_ns, (1u64 << 40) * 10);

    // 5. HPET: Nanoseconds to ticks conversion
    let ticks_conv = hpet::ns_to_ticks(5_000, 10_000_000); // 5 us @ 10ns/tick = 500 ticks
    assert_eq!(ticks_conv, 500);

    // 6. TSC: Zero frequency handling
    assert_eq!(tsc::ticks_to_ns(1_000, 0), 0);
    assert_eq!(tsc::ns_to_ticks(1_000, 0), 0);

    // 7. TSC: 3.0 GHz CPU (3,000,000,000 Hz) math
    let tsc_freq_3ghz = 3_000_000_000u64;
    // 3,000 ticks at 3 GHz should equal exactly 1,000 ns (1 us)
    let tsc_ns_1us = tsc::ticks_to_ns(3_000, tsc_freq_3ghz);
    assert_eq!(tsc_ns_1us, 1_000);

    // 1 second (1,000,000,000 ns) should convert to 3,000,000,000 ticks
    let tsc_ticks_1sec = tsc::ns_to_ticks(1_000_000_000, tsc_freq_3ghz);
    assert_eq!(tsc_ticks_1sec, 3_000_000_000);

    // 8. TSC: Large tick overflow resistance (2^40 ticks at 3.0 GHz)
    let tsc_large_ticks = 1u64 << 40;
    let tsc_large_ns = tsc::ticks_to_ns(tsc_large_ticks, tsc_freq_3ghz);
    assert_eq!(
        tsc_large_ns,
        (tsc_large_ticks as u128 * 1_000_000_000 / 3_000_000_000) as u64
    );

    // 9. Monotonic conversion behavior
    let ns_a = tsc::ticks_to_ns(10_000, tsc_freq_3ghz);
    let ns_b = tsc::ticks_to_ns(20_000, tsc_freq_3ghz);
    assert!(ns_b > ns_a);

    // 10. Tick & LAPIC divide configuration tests
    assert_eq!(lapic::divide_by_to_reg(1), Some(0x0B));
    assert_eq!(lapic::divide_by_to_reg(2), Some(0x00));
    assert_eq!(lapic::divide_by_to_reg(4), Some(0x01));
    assert_eq!(lapic::divide_by_to_reg(8), Some(0x02));
    assert_eq!(lapic::divide_by_to_reg(16), Some(0x03));
    assert_eq!(lapic::divide_by_to_reg(32), Some(0x08));
    assert_eq!(lapic::divide_by_to_reg(64), Some(0x09));
    assert_eq!(lapic::divide_by_to_reg(128), Some(0x0A));
    assert_eq!(lapic::divide_by_to_reg(3), None);
    assert_eq!(lapic::divide_by_to_reg(0), None);

    // 11. Tick interval conversion (1000 Hz -> 1,000,000 ns = 1 ms)
    let tick_interval_ns = 1_000_000_000u64 / tick::DEFAULT_TICK_FREQUENCY_HZ;
    assert_eq!(tick_interval_ns, 1_000_000);

    crate::serial_write(b"[VDBA:TIMER] Self-tests passed successfully!\r\n");
}

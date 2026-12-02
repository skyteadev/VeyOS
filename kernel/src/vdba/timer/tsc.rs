//! Time Stamp Counter (TSC) Clocksource Driver.
//!
//! Provides safe CPUID detection, invariant TSC verification, RDTSC/RDTSCP
//! counter reading, calibration against the HPET reference clock, and
//! overflow-safe tick-to-nanosecond conversion.

use super::Clocksource;
use crate::vdba::error::{VdbaError, VdbaResult};
use crate::vdba::timer::hpet;

/// Nanoseconds per second: 10^9
pub const NANOSECONDS_PER_SEC: u128 = 1_000_000_000;

/// TSC Hardware Controller State.
#[derive(Debug, Clone, Copy)]
pub struct TscDevice {
    pub available: bool,
    pub invariant: bool,
    pub has_rdtscp: bool,
    pub frequency_hz: u64,
    pub active: bool,
}

impl TscDevice {
    pub const fn empty() -> Self {
        Self {
            available: false,
            invariant: false,
            has_rdtscp: false,
            frequency_hz: 0,
            active: false,
        }
    }

    /// Read raw 64-bit Time Stamp Counter.
    #[inline]
    pub fn read_counter(&self) -> u64 {
        read_tsc()
    }

    /// Read serialized 64-bit Time Stamp Counter (with lfence / rdtscp).
    #[inline]
    pub fn read_counter_serialized(&self) -> u64 {
        read_tsc_serialized()
    }

    /// Convert TSC counter ticks to monotonic nanoseconds.
    #[inline]
    pub fn ticks_to_ns(&self, ticks: u64) -> u64 {
        ticks_to_ns(ticks, self.frequency_hz)
    }

    /// Convert nanoseconds to expected TSC counter ticks.
    #[inline]
    pub fn ns_to_ticks(&self, ns: u64) -> u64 {
        ns_to_ticks(ns, self.frequency_hz)
    }
}

impl Clocksource for TscDevice {
    fn name(&self) -> &'static str {
        if self.invariant {
            "TSC (invariant)"
        } else {
            "TSC"
        }
    }

    fn read_counter(&self) -> u64 {
        self.read_counter()
    }

    fn frequency_hz(&self) -> u64 {
        self.frequency_hz
    }

    fn counter_to_ns(&self, ticks: u64) -> u64 {
        self.ticks_to_ns(ticks)
    }

    fn is_monotonic(&self) -> bool {
        self.invariant
    }
}

static mut TSC_INSTANCE: TscDevice = TscDevice::empty();
static mut TSC_INITIALIZED: bool = false;

/// Low-level CPUID execution helper.
#[inline]
pub fn cpuid(leaf: u32, subleaf: u32) -> (u32, u32, u32, u32) {
    let res = core::arch::x86_64::__cpuid_count(leaf, subleaf);
    (res.eax, res.ebx, res.ecx, res.edx)
}

/// Check if the CPU supports the RDTSC instruction (CPUID.1:EDX[bit 4]).
pub fn detect_tsc_availability() -> bool {
    let (_eax, _ebx, _ecx, edx) = cpuid(1, 0);
    (edx & (1 << 4)) != 0
}

/// Check if the CPU supports Invariant TSC (CPUID.0x80000007:EDX[bit 8]).
pub fn detect_invariant_tsc() -> bool {
    let (max_ext, _ebx, _ecx, _edx) = cpuid(0x8000_0000, 0);
    if max_ext < 0x8000_0007 {
        return false;
    }
    let (_eax, _ebx, _ecx, edx) = cpuid(0x8000_0007, 0);
    (edx & (1 << 8)) != 0
}

/// Check if the CPU supports the RDTSCP instruction (CPUID.0x80000001:EDX[bit 27]).
pub fn detect_rdtscp() -> bool {
    let (max_ext, _ebx, _ecx, _edx) = cpuid(0x8000_0000, 0);
    if max_ext < 0x8000_0001 {
        return false;
    }
    let (_eax, _ebx, _ecx, edx) = cpuid(0x8000_0001, 0);
    (edx & (1 << 27)) != 0
}

/// Read the raw 64-bit Time Stamp Counter.
#[inline]
pub fn read_tsc() -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        core::arch::asm!(
            "rdtsc",
            out("eax") low,
            out("edx") high,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((high as u64) << 32) | (low as u64)
}

/// Read the serialized 64-bit Time Stamp Counter with pipeline fencing.
#[inline]
pub fn read_tsc_serialized() -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        core::arch::asm!(
            "lfence",
            "rdtsc",
            out("eax") low,
            out("edx") high,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((high as u64) << 32) | (low as u64)
}

/// Pure helper to convert TSC ticks into nanoseconds using u128 intermediate arithmetic.
pub const fn ticks_to_ns(ticks: u64, freq_hz: u64) -> u64 {
    if freq_hz == 0 {
        return 0;
    }
    let total_ns = (ticks as u128) * NANOSECONDS_PER_SEC;
    (total_ns / (freq_hz as u128)) as u64
}

/// Pure helper to convert nanoseconds into TSC ticks.
pub const fn ns_to_ticks(ns: u64, freq_hz: u64) -> u64 {
    if freq_hz == 0 {
        return 0;
    }
    let total_ticks = (ns as u128) * (freq_hz as u128);
    (total_ticks / NANOSECONDS_PER_SEC) as u64
}

/// Calibrate the TSC frequency against the HPET reference timer over a 10ms interval.
pub fn calibrate_against_hpet() -> VdbaResult<u64> {
    if !hpet::is_initialized() {
        return Err(VdbaError::DeviceFault);
    }

    let hpet_dev = hpet::get_instance().ok_or(VdbaError::DeviceFault)?;
    let hpet_period_fs = hpet_dev.period_fs;
    if hpet_period_fs == 0 {
        return Err(VdbaError::InvalidParameter);
    }

    // Target calibration interval: 10,000,000 ns = 10 ms
    const CALIBRATION_INTERVAL_NS: u64 = 10_000_000;
    let target_hpet_ticks = hpet::ns_to_ticks(CALIBRATION_INTERVAL_NS, hpet_period_fs);
    if target_hpet_ticks == 0 {
        return Err(VdbaError::InvalidParameter);
    }

    // Read initial reference points
    let hpet_start = hpet_dev.read_counter();
    let tsc_start = read_tsc_serialized();

    // Poll HPET until the target delta is reached
    while hpet_dev.read_counter().saturating_sub(hpet_start) < target_hpet_ticks {
        core::hint::spin_loop();
    }

    // Read final reference points
    let tsc_end = read_tsc_serialized();
    let hpet_end = hpet_dev.read_counter();

    let actual_hpet_ticks = hpet_end.saturating_sub(hpet_start);
    let actual_tsc_ticks = tsc_end.saturating_sub(tsc_start);

    let actual_ns = hpet::ticks_to_ns(actual_hpet_ticks, hpet_period_fs);
    if actual_ns == 0 || actual_tsc_ticks == 0 {
        return Err(VdbaError::DeviceFault);
    }

    // Calculate frequency: (tsc_ticks * 10^9) / actual_ns
    let freq_hz = ((actual_tsc_ticks as u128 * NANOSECONDS_PER_SEC) / (actual_ns as u128)) as u64;

    // Sanity check: Frequency must be between 100 MHz and 100 GHz
    if !(100_000_000..=100_000_000_000).contains(&freq_hz) {
        return Err(VdbaError::DeviceFault);
    }

    Ok(freq_hz)
}

/// Returns true if the TSC driver has completed initialization.
pub fn is_initialized() -> bool {
    unsafe { TSC_INITIALIZED }
}

/// Returns a reference to the global TSC instance if initialized.
pub fn get_instance() -> Option<&'static TscDevice> {
    unsafe {
        if TSC_INITIALIZED {
            Some(&TSC_INSTANCE)
        } else {
            None
        }
    }
}

/// Read the current raw TSC counter value.
pub fn read_counter() -> u64 {
    if let Some(tsc) = get_instance() {
        tsc.read_counter()
    } else {
        read_tsc()
    }
}

/// Returns the calibrated frequency of the TSC in Hz.
pub fn frequency_hz() -> u64 {
    if let Some(tsc) = get_instance() {
        tsc.frequency_hz
    } else {
        0
    }
}

/// Detect and initialize the TSC clocksource.
pub fn init() -> VdbaResult<TscDevice> {
    crate::serial_write(b"[VDBA:TSC] Detecting TSC...\r\n");

    let available = detect_tsc_availability();
    crate::serial_write(b"[VDBA:TSC] TSC available: ");
    crate::serial_write(if available { b"yes\r\n" } else { b"no\r\n" });

    if !available {
        crate::serial_write(b"[VDBA:TSC] TSC unavailable or unsuitable\r\n");
        return Err(VdbaError::NotSupported);
    }

    let invariant = detect_invariant_tsc();
    let has_rdtscp = detect_rdtscp();

    crate::serial_write(b"[VDBA:TSC] Invariant TSC: ");
    crate::serial_write(if invariant { b"yes\r\n" } else { b"no\r\n" });

    crate::serial_write(b"[VDBA:TSC] Calibrating against HPET...\r\n");

    let freq_hz = match calibrate_against_hpet() {
        Ok(f) => f,
        Err(e) => {
            crate::serial_write(b"[VDBA:TSC:WARN] Calibration failed: ");
            crate::serial_write(e.as_str().as_bytes());
            crate::serial_write(b"\r\n");
            crate::serial_write(b"[VDBA:TSC] TSC unavailable or unsuitable\r\n");
            return Err(e);
        }
    };

    crate::serial_write(b"[VDBA:TSC] Calibrated frequency: ");
    crate::serial_dec(freq_hz);
    crate::serial_write(b" Hz\r\n");

    let dev = TscDevice {
        available: true,
        invariant,
        has_rdtscp,
        frequency_hz: freq_hz,
        active: true,
    };

    unsafe {
        TSC_INSTANCE = dev;
        TSC_INITIALIZED = true;
    }

    Ok(dev)
}

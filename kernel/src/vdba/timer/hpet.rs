//! High Precision Event Timer (HPET) Driver.
//!
//! Provides memory-mapped configuration of the IA-PC High Precision Event Timer,
//! monotonic high-resolution timekeeping, and tick-to-nanosecond conversions.

use crate::vdba::error::{VdbaError, VdbaResult};

// HPET Register Byte Offsets (HPET Spec 1.0a)
pub const HPET_REG_GCAP_ID: usize = 0x000;
pub const HPET_REG_GEN_CONF: usize = 0x010;
pub const HPET_REG_GINTR_STA: usize = 0x020;
pub const HPET_REG_MAIN_CNT: usize = 0x0F0;
pub const HPET_REG_TIMER_CONF_BASE: usize = 0x100;
pub const HPET_REG_TIMER_COMP_BASE: usize = 0x108;
pub const HPET_REG_TIMER_FSB_BASE: usize = 0x110;
pub const HPET_TIMER_STRIDE: usize = 0x020;

// Configuration and Capability Bitfield Masks
pub const HPET_CONF_ENABLE: u64 = 1 << 0;
pub const HPET_CONF_LEG_RT: u64 = 1 << 1;
pub const HPET_CAP_COUNT_SIZE_64BIT: u64 = 1 << 13;
pub const HPET_CAP_LEG_RT_CAPABLE: u64 = 1 << 15;

// Femtoseconds per second: 10^15
pub const FEMTOSECONDS_PER_SEC: u128 = 1_000_000_000_000_000;
// Femtoseconds per nanosecond: 10^6
pub const FEMTOSECONDS_PER_NS: u128 = 1_000_000;

/// HPET Hardware Controller State.
#[derive(Debug, Clone, Copy)]
pub struct HpetDevice {
    pub base_virt: usize,
    pub period_fs: u32,
    pub frequency_hz: u64,
    pub is_64bit: bool,
    pub num_timers: u8,
    pub vendor_id: u16,
    pub rev_id: u8,
    pub active: bool,
}

impl HpetDevice {
    pub const fn empty() -> Self {
        Self {
            base_virt: 0,
            period_fs: 0,
            frequency_hz: 0,
            is_64bit: false,
            num_timers: 0,
            vendor_id: 0,
            rev_id: 0,
            active: false,
        }
    }

    /// Read a 64-bit MMIO register from the HPET.
    #[inline]
    pub fn read_reg64(&self, offset: usize) -> u64 {
        if self.base_virt == 0 {
            return 0;
        }
        unsafe {
            let ptr = (self.base_virt + offset) as *const u64;
            core::ptr::read_volatile(ptr)
        }
    }

    /// Write a 64-bit MMIO register to the HPET.
    #[inline]
    pub fn write_reg64(&self, offset: usize, value: u64) {
        if self.base_virt != 0 {
            unsafe {
                let ptr = (self.base_virt + offset) as *mut u64;
                core::ptr::write_volatile(ptr, value);
            }
        }
    }

    /// Read the monotonic main counter.
    #[inline]
    pub fn read_counter(&self) -> u64 {
        self.read_reg64(HPET_REG_MAIN_CNT)
    }

    /// Write the main counter value.
    #[inline]
    pub fn write_counter(&self, value: u64) {
        self.write_reg64(HPET_REG_MAIN_CNT, value);
    }

    /// Enable the HPET main counter.
    pub fn enable(&self) {
        let conf = self.read_reg64(HPET_REG_GEN_CONF);
        // Enable counter, keep Legacy Replacement Route disabled for native APIC operation
        self.write_reg64(HPET_REG_GEN_CONF, conf | HPET_CONF_ENABLE);
    }

    /// Disable the HPET main counter.
    pub fn disable(&self) {
        let conf = self.read_reg64(HPET_REG_GEN_CONF);
        self.write_reg64(HPET_REG_GEN_CONF, conf & !HPET_CONF_ENABLE);
    }

    /// Convert raw counter ticks to monotonic nanoseconds.
    #[inline]
    pub fn ticks_to_ns(&self, ticks: u64) -> u64 {
        ticks_to_ns(ticks, self.period_fs)
    }

    /// Convert nanoseconds to expected counter ticks.
    #[inline]
    pub fn ns_to_ticks(&self, ns: u64) -> u64 {
        ns_to_ticks(ns, self.period_fs)
    }
}

impl super::Clocksource for HpetDevice {
    fn name(&self) -> &'static str {
        "HPET"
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
        true
    }
}

static mut HPET_INSTANCE: HpetDevice = HpetDevice::empty();
static mut HPET_INITIALIZED: bool = false;

/// Pure helper to convert HPET tick period (femtoseconds) to clock frequency (Hz).
pub const fn period_to_freq_hz(period_fs: u32) -> u64 {
    if period_fs == 0 {
        return 0;
    }
    (FEMTOSECONDS_PER_SEC / (period_fs as u128)) as u64
}

/// Pure helper to convert counter ticks into nanoseconds using u128 intermediate arithmetic.
pub const fn ticks_to_ns(ticks: u64, period_fs: u32) -> u64 {
    if period_fs == 0 {
        return 0;
    }
    let total_fs = (ticks as u128) * (period_fs as u128);
    (total_fs / FEMTOSECONDS_PER_NS) as u64
}

/// Pure helper to convert nanoseconds into counter ticks.
pub const fn ns_to_ticks(ns: u64, period_fs: u32) -> u64 {
    if period_fs == 0 {
        return 0;
    }
    let total_fs = (ns as u128) * FEMTOSECONDS_PER_NS;
    (total_fs / (period_fs as u128)) as u64
}

/// Returns true if the HPET driver has completed initialization.
pub fn is_initialized() -> bool {
    unsafe { HPET_INITIALIZED }
}

/// Returns a reference to the global HPET instance if initialized.
pub fn get_instance() -> Option<&'static HpetDevice> {
    unsafe {
        if HPET_INITIALIZED {
            Some(&HPET_INSTANCE)
        } else {
            None
        }
    }
}

/// Read the current monotonic HPET counter value.
pub fn read_counter() -> u64 {
    if let Some(hpet) = get_instance() {
        hpet.read_counter()
    } else {
        0
    }
}

/// Returns the operational frequency of the HPET main counter in Hz.
pub fn frequency_hz() -> u64 {
    if let Some(hpet) = get_instance() {
        hpet.frequency_hz
    } else {
        0
    }
}

/// Initialize the HPET hardware at the specified physical address.
pub fn init(base_phys: u64) -> VdbaResult<()> {
    if base_phys == 0 || base_phys > 0xFFFF_FFFF_FFFF {
        return Err(VdbaError::InvalidParameter);
    }

    let mut dev = HpetDevice {
        base_virt: base_phys as usize,
        period_fs: 0,
        frequency_hz: 0,
        is_64bit: false,
        num_timers: 0,
        vendor_id: 0,
        rev_id: 0,
        active: false,
    };

    // 1. Read General Capabilities and ID Register
    let gcap = dev.read_reg64(HPET_REG_GCAP_ID);
    if gcap == 0 || gcap == 0xFFFF_FFFF_FFFF_FFFF {
        return Err(VdbaError::DeviceNotFound);
    }

    let rev_id = (gcap & 0xFF) as u8;
    let num_timers = (((gcap >> 8) & 0x1F) as u8) + 1;
    let is_64bit = (gcap & HPET_CAP_COUNT_SIZE_64BIT) != 0;
    let vendor_id = ((gcap >> 16) & 0xFFFF) as u16;
    let period_fs = (gcap >> 32) as u32;

    // Period must be non-zero and compliant with HPET specification (<= 100,000,000 fs = 100 ns)
    if period_fs == 0 || period_fs > 0x05F5_E100 {
        return Err(VdbaError::NotSupported);
    }

    let freq_hz = period_to_freq_hz(period_fs);

    dev.rev_id = rev_id;
    dev.num_timers = num_timers;
    dev.is_64bit = is_64bit;
    dev.vendor_id = vendor_id;
    dev.period_fs = period_fs;
    dev.frequency_hz = freq_hz;

    // 2. Disable HPET before configuring counter
    dev.disable();

    // 3. Reset main counter to zero
    dev.write_counter(0);

    // 4. Clear any pending level-triggered interrupt status flags
    dev.write_reg64(HPET_REG_GINTR_STA, 0xFFFF_FFFF);

    // 5. Enable HPET
    dev.enable();

    // 6. Verify main counter is advancing
    let start = dev.read_counter();
    let mut advanced = false;
    for _ in 0..10_000 {
        core::hint::spin_loop();
        if dev.read_counter() > start {
            advanced = true;
            break;
        }
    }

    if !advanced {
        return Err(VdbaError::DeviceFault);
    }

    dev.active = true;

    unsafe {
        HPET_INSTANCE = dev;
        HPET_INITIALIZED = true;
    }

    crate::serial_write(b"[VDBA:HPET] HPET initialized @ ");
    crate::serial_hex64(base_phys);
    crate::serial_write(b", period=");
    crate::serial_dec(period_fs as u64);
    crate::serial_write(b" fs, freq=");
    crate::serial_dec(freq_hz);
    crate::serial_write(b" Hz, 64-bit=");
    crate::serial_write(if is_64bit { b"yes" } else { b"no" });
    crate::serial_write(b", timers=");
    crate::serial_dec(num_timers as u64);
    crate::serial_write(b"\r\n");

    Ok(())
}

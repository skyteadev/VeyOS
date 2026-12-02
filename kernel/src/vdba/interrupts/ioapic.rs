//! I/O APIC (Input/Output Advanced Programmable Interrupt Controller) Driver.
//!
//! Handles multi-I/O APIC discovery, redirection table programming, GSI mapping,
//! interrupt polarity and trigger mode configuration.

use crate::heap::IrqSpinlock;
use crate::vdba::error::{VdbaError, VdbaResult};

pub const MAX_IO_APICS: usize = 8;
pub const MAX_REDIR_PER_IOAPIC: usize = 64;

// I/O APIC Direct Memory-Mapped Register Offsets
pub const IOREGSEL: usize = 0x00;
pub const IOWIN: usize = 0x10;

// I/O APIC Indirect Register Indices
pub const IOAPIC_REG_ID: u8 = 0x00;
pub const IOAPIC_REG_VERSION: u8 = 0x01;
pub const IOAPIC_REG_ARB: u8 = 0x02;
pub const IOAPIC_REG_REDIR_BASE: u8 = 0x10;

// Redirection Table Entry Bitfield Masks
pub const REDIR_DELIVERY_FIXED: u64 = 0x0000;
pub const REDIR_DEST_PHYSICAL: u64 = 0x0000;
pub const REDIR_POLARITY_ACTIVE_LOW: u64 = 1 << 13;
pub const REDIR_TRIGGER_LEVEL: u64 = 1 << 15;
pub const REDIR_MASKED: u64 = 1 << 16;

/// Structure representing a registered I/O APIC instance.
#[derive(Debug, Clone, Copy)]
pub struct IoApicDevice {
    pub id: u8,
    pub base_virtual: usize,
    pub gsi_base: u32,
    pub max_entries: usize,
    pub active: bool,
}

impl IoApicDevice {
    pub const fn empty() -> Self {
        Self {
            id: 0,
            base_virtual: 0,
            gsi_base: 0,
            max_entries: 0,
            active: false,
        }
    }

    /// Read an indirect 32-bit register from this I/O APIC.
    pub fn read_reg(&self, index: u8) -> u32 {
        if self.base_virtual == 0 {
            return 0;
        }
        unsafe {
            let regsel = (self.base_virtual + IOREGSEL) as *mut u32;
            let iowin = (self.base_virtual + IOWIN) as *const u32;
            core::ptr::write_volatile(regsel, index as u32);
            core::ptr::read_volatile(iowin)
        }
    }

    /// Write an indirect 32-bit register to this I/O APIC.
    pub fn write_reg(&self, index: u8, value: u32) {
        if self.base_virtual != 0 {
            unsafe {
                let regsel = (self.base_virtual + IOREGSEL) as *mut u32;
                let iowin = (self.base_virtual + IOWIN) as *mut u32;
                core::ptr::write_volatile(regsel, index as u32);
                core::ptr::write_volatile(iowin, value);
            }
        }
    }

    /// Read a 64-bit redirection table entry.
    pub fn read_redirection(&self, index: usize) -> u64 {
        let low_idx = IOAPIC_REG_REDIR_BASE + (index as u8 * 2);
        let low = self.read_reg(low_idx) as u64;
        let high = self.read_reg(low_idx + 1) as u64;
        (high << 32) | low
    }

    /// Write a 64-bit redirection table entry.
    pub fn write_redirection(&self, index: usize, entry: u64) {
        let low_idx = IOAPIC_REG_REDIR_BASE + (index as u8 * 2);
        let low = entry as u32;
        let high = (entry >> 32) as u32;
        self.write_reg(low_idx, low);
        self.write_reg(low_idx + 1, high);
    }
}

static IOAPIC_LOCK: IrqSpinlock = IrqSpinlock::new();
static mut IOAPICS: [IoApicDevice; MAX_IO_APICS] = [IoApicDevice::empty(); MAX_IO_APICS];
static mut IOAPIC_COUNT: usize = 0;

/// Pure helper to encode a 64-bit I/O APIC redirection entry.
pub fn encode_redirection_entry(
    vector: u8,
    destination_apic_id: u8,
    active_low: bool,
    level_triggered: bool,
    masked: bool,
) -> u64 {
    let mut entry = (vector as u64) & 0xFF;

    if active_low {
        entry |= REDIR_POLARITY_ACTIVE_LOW;
    }
    if level_triggered {
        entry |= REDIR_TRIGGER_LEVEL;
    }
    if masked {
        entry |= REDIR_MASKED;
    }

    entry |= (destination_apic_id as u64) << 56;
    entry
}

/// Pure helper to decode a 64-bit I/O APIC redirection entry.
pub fn decode_redirection_entry(entry: u64) -> (u8, u8, bool, bool, bool) {
    let vector = (entry & 0xFF) as u8;
    let active_low = (entry & REDIR_POLARITY_ACTIVE_LOW) != 0;
    let level_triggered = (entry & REDIR_TRIGGER_LEVEL) != 0;
    let masked = (entry & REDIR_MASKED) != 0;
    let dest_apic_id = ((entry >> 56) & 0xFF) as u8;
    (vector, dest_apic_id, active_low, level_triggered, masked)
}

/// Register and initialize an I/O APIC found via ACPI MADT.
pub fn register_ioapic(id: u8, base_phys: u64, gsi_base: u32) -> VdbaResult<()> {
    if base_phys == 0 || base_phys > 0xFFFF_FFFF_FFFF {
        return Err(VdbaError::InvalidParameter);
    }

    let rflags = IOAPIC_LOCK.lock();

    unsafe {
        if IOAPIC_COUNT >= MAX_IO_APICS {
            IOAPIC_LOCK.unlock(rflags);
            return Err(VdbaError::RegistryFull);
        }

        let mut dev = IoApicDevice {
            id,
            base_virtual: base_phys as usize,
            gsi_base,
            max_entries: 0,
            active: true,
        };

        // Query version register to get max redirection entries
        let ver = dev.read_reg(IOAPIC_REG_VERSION);
        let max_redir = (((ver >> 16) & 0xFF) as usize) + 1;
        dev.max_entries = max_redir.min(MAX_REDIR_PER_IOAPIC);

        // Mask all redirection entries by default during initialization
        for i in 0..dev.max_entries {
            let masked_entry = encode_redirection_entry(0x20 + (i as u8), 0, false, false, true);
            dev.write_redirection(i, masked_entry);
        }

        IOAPICS[IOAPIC_COUNT] = dev;
        IOAPIC_COUNT += 1;
    }

    IOAPIC_LOCK.unlock(rflags);
    Ok(())
}

/// Find the I/O APIC index responsible for handling the given Global System Interrupt (GSI).
fn find_ioapic_for_gsi(gsi: u32) -> Option<(usize, usize)> {
    unsafe {
        for (i, dev) in IOAPICS[..IOAPIC_COUNT].iter().enumerate() {
            if dev.active
                && gsi >= dev.gsi_base
                && (gsi as usize) < (dev.gsi_base as usize + dev.max_entries)
            {
                let offset = (gsi - dev.gsi_base) as usize;
                return Some((i, offset));
            }
        }
    }
    None
}

/// Configure and route a GSI to a designated IDT vector and destination CPU.
pub fn configure_gsi(
    gsi: u32,
    vector: u8,
    destination_apic_id: u8,
    active_low: bool,
    level_triggered: bool,
    masked: bool,
) -> VdbaResult<()> {
    if vector < 0x20 {
        return Err(VdbaError::InvalidParameter); // Never route onto CPU exceptions
    }

    let rflags = IOAPIC_LOCK.lock();

    let (dev_idx, entry_idx) = match find_ioapic_for_gsi(gsi) {
        Some(res) => res,
        None => {
            IOAPIC_LOCK.unlock(rflags);
            return Err(VdbaError::DeviceNotFound);
        }
    };

    let entry = encode_redirection_entry(
        vector,
        destination_apic_id,
        active_low,
        level_triggered,
        masked,
    );

    unsafe {
        IOAPICS[dev_idx].write_redirection(entry_idx, entry);
    }

    IOAPIC_LOCK.unlock(rflags);
    Ok(())
}

/// Mask a specific Global System Interrupt (GSI).
pub fn mask_gsi(gsi: u32) -> VdbaResult<()> {
    let rflags = IOAPIC_LOCK.lock();

    let (dev_idx, entry_idx) = match find_ioapic_for_gsi(gsi) {
        Some(res) => res,
        None => {
            IOAPIC_LOCK.unlock(rflags);
            return Err(VdbaError::DeviceNotFound);
        }
    };

    unsafe {
        let current = IOAPICS[dev_idx].read_redirection(entry_idx);
        IOAPICS[dev_idx].write_redirection(entry_idx, current | REDIR_MASKED);
    }

    IOAPIC_LOCK.unlock(rflags);
    Ok(())
}

/// Unmask a specific Global System Interrupt (GSI).
pub fn unmask_gsi(gsi: u32) -> VdbaResult<()> {
    let rflags = IOAPIC_LOCK.lock();

    let (dev_idx, entry_idx) = match find_ioapic_for_gsi(gsi) {
        Some(res) => res,
        None => {
            IOAPIC_LOCK.unlock(rflags);
            return Err(VdbaError::DeviceNotFound);
        }
    };

    unsafe {
        let current = IOAPICS[dev_idx].read_redirection(entry_idx);
        IOAPICS[dev_idx].write_redirection(entry_idx, current & !REDIR_MASKED);
    }

    IOAPIC_LOCK.unlock(rflags);
    Ok(())
}

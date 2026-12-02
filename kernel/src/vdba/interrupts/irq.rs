//! IRQ Routing Layer for VDBA Interrupt Subsystem.
//!
//! Provides translation from legacy ISA IRQ lines to ACPI MADT Global System
//! Interrupts (GSIs), I/O APIC redirection table configuration, and EOI handling.

use crate::port::outb;
use crate::vdba::acpi::resolve_isa_irq;
use crate::vdba::error::{VdbaError, VdbaResult};
use crate::vdba::interrupts::ioapic;
use crate::vdba::interrupts::lapic;

// Hardware Interrupt Vector Allocation Map
pub const IRQ_VECTOR_BASE: u8 = 0x20; // Vectors 0x20..=0x2F for legacy ISA IRQ 0..15
pub const IRQ_VECTOR_TIMER: u8 = 0x20; // IRQ0 (Timer) remapped vector
pub const IRQ_VECTOR_KEYBOARD: u8 = 0x21; // IRQ1 (Keyboard) remapped vector
pub const IRQ_VECTOR_MOUSE: u8 = 0x2C; // IRQ12 (Mouse) remapped vector
pub const IRQ_VECTOR_LAPIC_TIMER: u8 = 0x40; // Dedicated LAPIC timer vector
pub const IRQ_VECTOR_SPURIOUS: u8 = 0xFF; // Spurious interrupt vector

/// Decoded IRQ Route metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IrqRoute {
    pub isa_irq: u8,
    pub gsi: u32,
    pub vector: u8,
    pub active_low: bool,
    pub level_triggered: bool,
    pub destination_apic_id: u8,
}

/// Fully mask both Master (0x21) and Slave (0xA1) 8259 PIC controllers.
pub fn disable_legacy_pic() {
    unsafe {
        outb(0x21, 0xFF);
        outb(0xA1, 0xFF);
    }
}

/// Send End-Of-Interrupt to the Local APIC.
#[inline]
pub fn end_of_interrupt() {
    lapic::send_eoi();
}

/// Route a legacy ISA IRQ (0..15) to a specific IDT vector and target APIC ID.
///
/// Uses ACPI MADT Interrupt Source Overrides to determine the correct GSI, polarity,
/// and trigger mode.
pub fn route_isa_irq(isa_irq: u8, vector: u8, dest_apic_id: u8) -> VdbaResult<IrqRoute> {
    if vector < IRQ_VECTOR_BASE {
        return Err(VdbaError::InvalidParameter); // Disallow mapping onto CPU exceptions
    }

    let (gsi, active_low, level_triggered) = resolve_isa_irq(isa_irq);

    ioapic::configure_gsi(
        gsi,
        vector,
        dest_apic_id,
        active_low,
        level_triggered,
        false, // Unmasked and active
    )?;

    Ok(IrqRoute {
        isa_irq,
        gsi,
        vector,
        active_low,
        level_triggered,
        destination_apic_id: dest_apic_id,
    })
}

/// Mask a legacy ISA IRQ.
pub fn mask_irq(isa_irq: u8) -> VdbaResult<()> {
    let (gsi, _, _) = resolve_isa_irq(isa_irq);
    ioapic::mask_gsi(gsi)
}

/// Unmask a legacy ISA IRQ.
pub fn unmask_irq(isa_irq: u8) -> VdbaResult<()> {
    let (gsi, _, _) = resolve_isa_irq(isa_irq);
    ioapic::unmask_gsi(gsi)
}

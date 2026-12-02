//! VDBA Interrupt Controller Subsystem (IDT, LAPIC, I/O APIC, IRQ Routing).
//!
//! Provides hardware interrupt dispatching, APIC timer test, and clean translation
//! from legacy ISA interrupts to modern APIC/GSI delivery.

pub mod idt;
pub mod ioapic;
pub mod irq;
pub mod lapic;

pub use idt::{init_idt, IdtEntry, TIMER_TICK_COUNT};
pub use ioapic::{
    configure_gsi, decode_redirection_entry, encode_redirection_entry, mask_gsi, register_ioapic,
    unmask_gsi, IoApicDevice,
};
pub use irq::{
    disable_legacy_pic, end_of_interrupt, mask_irq, route_isa_irq, unmask_irq, IrqRoute,
    IRQ_VECTOR_BASE, IRQ_VECTOR_KEYBOARD, IRQ_VECTOR_LAPIC_TIMER, IRQ_VECTOR_MOUSE,
    IRQ_VECTOR_SPURIOUS, IRQ_VECTOR_TIMER,
};
pub use lapic::{
    get_id as lapic_get_id, get_version as lapic_get_version,
    is_initialized as lapic_is_initialized, send_eoi as lapic_send_eoi, start_periodic_timer,
    stop_timer,
};

use crate::vdba::acpi::get_system_info;
use crate::vdba::error::{VdbaError, VdbaResult};

static mut INTERRUPTS_INITIALIZED: bool = false;

/// Returns true if the VDBA Interrupt Subsystem is fully initialized.
pub fn is_initialized() -> bool {
    unsafe { INTERRUPTS_INITIALIZED }
}

/// Initialize IDT, LAPIC, I/O APICs, and IRQ routing using ACPI MADT information.
pub fn init() -> VdbaResult<()> {
    if is_initialized() {
        return Ok(());
    }

    crate::serial_write(b"[VDBA:INT] Initializing Interrupt Controller Subsystem...\r\n");

    // 1. Run hardware-independent unit tests
    run_interrupt_selftests();

    // 2. Mask legacy 8259 PIC controllers to prevent spurious interrupts
    disable_legacy_pic();

    // 3. Load IDT with CPU exception and interrupt gates
    init_idt();
    crate::serial_write(b"[VDBA:INT] IDT loaded\r\n");

    // 4. Retrieve ACPI MADT Hardware Topology
    let acpi_info = get_system_info();
    let madt_info = acpi_info.and_then(|info| info.madt);

    let lapic_phys = match madt_info {
        Some(madt) => madt.local_apic_address,
        None => {
            crate::serial_write(b"[VDBA:INT:WARN] No MADT found, using default LAPIC address\r\n");
            0xFEE0_0000
        }
    };

    // 5. Initialize and enable Local APIC
    lapic::init(lapic_phys)?;
    let lapic_id = lapic_get_id();
    crate::serial_write(b"[VDBA:INT] LAPIC enabled: id=");
    crate::serial_dec(lapic_id as u64);
    crate::serial_write(b", ver=");
    crate::serial_hex8(lapic_get_version());
    crate::serial_write(b"\r\n");

    // 6. Discover and initialize all I/O APICs from MADT
    if let Some(madt) = madt_info {
        for ioapic_slot in madt.io_apics[..madt.io_apic_count].iter().flatten() {
            register_ioapic(
                ioapic_slot.id,
                ioapic_slot.address as u64,
                ioapic_slot.gsi_base,
            )?;
            crate::serial_write(b"[VDBA:INT] IOAPIC discovered: id=");
            crate::serial_dec(ioapic_slot.id as u64);
            crate::serial_write(b" base=");
            crate::serial_hex64(ioapic_slot.address as u64);
            crate::serial_write(b", gsi_base=");
            crate::serial_dec(ioapic_slot.gsi_base as u64);
            crate::serial_write(b"\r\n");
        }
    } else {
        // Fallback standard default I/O APIC
        let _ = register_ioapic(2, 0xFEC0_0000, 0);
        crate::serial_write(b"[VDBA:INT] Default IOAPIC registered at 0xFEC00000\r\n");
    }

    // 7. Route legacy ISA IRQs (Timer IRQ0 and Keyboard IRQ1)
    route_isa_irq(0, IRQ_VECTOR_TIMER, lapic_id)?;
    route_isa_irq(1, IRQ_VECTOR_KEYBOARD, lapic_id)?;
    crate::serial_write(b"[VDBA:INT] IRQ routing initialized (IRQ0->0x20, IRQ1->0x21)\r\n");

    unsafe {
        INTERRUPTS_INITIALIZED = true;
    }

    Ok(())
}

/// Hardware-independent unit/self-tests for vector allocation and APIC encoding logic.
pub fn run_interrupt_selftests() {
    crate::serial_write(b"[VDBA:INT] Running hardware-independent self-tests...\r\n");

    // 1. Exception vector range protection
    const { assert!(IRQ_VECTOR_BASE >= 0x20) };
    assert_eq!(route_isa_irq(0, 0x10, 0), Err(VdbaError::InvalidParameter));
    assert_eq!(route_isa_irq(0, 0x00, 0), Err(VdbaError::InvalidParameter));
    assert_eq!(route_isa_irq(0, 0x1F, 0), Err(VdbaError::InvalidParameter));

    // 2. Redirection entry bitfield encoding & decoding verification
    let encoded = encode_redirection_entry(
        0x25,  // Vector
        3,     // Destination APIC ID
        true,  // Active-Low
        true,  // Level-Triggered
        false, // Unmasked
    );

    let (vec, dest, active_low, level, masked) = decode_redirection_entry(encoded);
    assert_eq!(vec, 0x25);
    assert_eq!(dest, 3);
    assert!(active_low);
    assert!(level);
    assert!(!masked);

    // 3. Masked Redirection entry verification
    let encoded_masked = encode_redirection_entry(0x40, 0, false, false, true);
    let (vec_m, dest_m, low_m, level_m, masked_m) = decode_redirection_entry(encoded_masked);
    assert_eq!(vec_m, 0x40);
    assert_eq!(dest_m, 0);
    assert!(!low_m);
    assert!(!level_m);
    assert!(masked_m);

    crate::serial_write(b"[VDBA:INT] Self-tests passed successfully!\r\n");
}

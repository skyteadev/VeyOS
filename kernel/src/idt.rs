//! Interrupt Descriptor Table (IDT) shim delegating to VDBA Interrupt Subsystem.

pub use crate::vdba::interrupts::idt::{
    init_idt as init, ExceptionFrame, IdtEntry, Registers, TIMER_TICK_COUNT,
};
pub use crate::vdba::interrupts::lapic::send_eoi;

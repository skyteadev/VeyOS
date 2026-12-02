//! VDBA Interrupt (IRQ) abstraction and dispatch table.

use crate::heap::IrqSpinlock;
use crate::idt::send_eoi;
use crate::port::{inb, io_wait, outb};
use crate::vdba::error::{VdbaError, VdbaResult};

pub const MAX_IRQS: usize = 16;
const PIC1_DATA: u16 = 0x21;
const PIC2_DATA: u16 = 0xA1;

pub type IrqHandlerFn = fn(irq: u8);

static IRQ_LOCK: IrqSpinlock = IrqSpinlock::new();
static mut IRQ_HANDLERS: [Option<IrqHandlerFn>; MAX_IRQS] = [None; MAX_IRQS];

/// Register an interrupt callback handler for the specified hardware IRQ (0..15).
pub fn register_irq_handler(irq: u8, handler: IrqHandlerFn) -> VdbaResult<()> {
    if irq as usize >= MAX_IRQS {
        return Err(VdbaError::InvalidParameter);
    }

    let rflags = IRQ_LOCK.lock();
    unsafe {
        if IRQ_HANDLERS[irq as usize].is_some() {
            IRQ_LOCK.unlock(rflags);
            return Err(VdbaError::AlreadyRegistered);
        }
        IRQ_HANDLERS[irq as usize] = Some(handler);
        unmask_irq_internal(irq);
    }
    IRQ_LOCK.unlock(rflags);
    Ok(())
}

/// Unregister the interrupt handler for the specified IRQ.
pub fn unregister_irq_handler(irq: u8) -> VdbaResult<()> {
    if irq as usize >= MAX_IRQS {
        return Err(VdbaError::InvalidParameter);
    }

    let rflags = IRQ_LOCK.lock();
    unsafe {
        if IRQ_HANDLERS[irq as usize].is_none() {
            IRQ_LOCK.unlock(rflags);
            return Err(VdbaError::DeviceNotFound);
        }
        IRQ_HANDLERS[irq as usize] = None;
        mask_irq_internal(irq);
    }
    IRQ_LOCK.unlock(rflags);
    Ok(())
}

/// Dispatch a hardware IRQ to its registered VDBA handler.
/// Returns true if a handler was registered and executed.
pub fn dispatch_irq(irq: u8) -> bool {
    if irq as usize >= MAX_IRQS {
        return false;
    }

    let handler = unsafe { IRQ_HANDLERS[irq as usize] };

    if let Some(f) = handler {
        f(irq);
        send_eoi();
        true
    } else {
        false
    }
}

/// Check if an IRQ handler is currently registered.
pub fn is_irq_registered(irq: u8) -> bool {
    if irq as usize >= MAX_IRQS {
        return false;
    }
    let rflags = IRQ_LOCK.lock();
    let res = unsafe { IRQ_HANDLERS[irq as usize].is_some() };
    IRQ_LOCK.unlock(rflags);
    res
}

unsafe fn unmask_irq_internal(irq: u8) {
    let port = if irq < 8 { PIC1_DATA } else { PIC2_DATA };
    let line = if irq < 8 { irq } else { irq - 8 };
    let mask = inb(port) & !(1 << line);
    outb(port, mask);
    io_wait();
}

unsafe fn mask_irq_internal(irq: u8) {
    let port = if irq < 8 { PIC1_DATA } else { PIC2_DATA };
    let line = if irq < 8 { irq } else { irq - 8 };
    let mask = inb(port) | (1 << line);
    outb(port, mask);
    io_wait();
}

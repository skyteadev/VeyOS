//! xHCI Device Context, Input Context, Slot, and Endpoint Context Structures.
//!
//! Compliant with xHCI Specification Revision 1.2, Section 6.2.

use crate::vdba::usb::device::UsbSpeed;

// Endpoint Types (xHCI Spec Table 6-58)
pub const EP_TYPE_NOT_VALID: u32 = 0;
pub const EP_TYPE_ISOCH_OUT: u32 = 1;
pub const EP_TYPE_BULK_OUT: u32 = 2;
pub const EP_TYPE_INTERRUPT_OUT: u32 = 3;
pub const EP_TYPE_CONTROL: u32 = 4;
pub const EP_TYPE_ISOCH_IN: u32 = 5;
pub const EP_TYPE_BULK_IN: u32 = 6;
pub const EP_TYPE_INTERRUPT_IN: u32 = 7;

/// Convert UsbSpeed to xHCI Slot Context Speed code.
pub const fn speed_to_slot_speed(speed: UsbSpeed) -> u32 {
    match speed {
        UsbSpeed::Full => 1,
        UsbSpeed::Low => 2,
        UsbSpeed::High => 3,
        UsbSpeed::Super => 4,
        UsbSpeed::SuperPlus => 5,
    }
}

/// Calculate xHCI Endpoint Index (1..31) from endpoint number and direction.
/// EP0 = 1, EP1 OUT = 2, EP1 IN = 3, EP2 OUT = 4, EP2 IN = 5, etc.
pub const fn endpoint_index(ep_num: u8, is_in: bool) -> usize {
    if ep_num == 0 {
        1
    } else {
        (ep_num as usize * 2) + (if is_in { 1 } else { 0 })
    }
}

/// Raw 32-byte context entry.
#[repr(C, align(32))]
#[derive(Debug, Clone, Copy)]
pub struct RawContext {
    pub dwords: [u32; 8],
}

impl RawContext {
    pub const fn empty() -> Self {
        Self { dwords: [0; 8] }
    }
}

/// Calculate pointer to context entry `index` based on `csz_64` (32 or 64 bytes per context).
pub fn get_context_ptr(base: *mut RawContext, index: usize, csz_64: bool) -> *mut RawContext {
    let stride = if csz_64 { 64 } else { 32 };
    ((base as usize) + (index * stride)) as *mut RawContext
}

/// Helper for building Slot Context fields.
pub struct SlotContextBuilder;

impl SlotContextBuilder {
    pub fn build(
        context: &mut RawContext,
        speed: UsbSpeed,
        root_hub_port: u8,
        context_entries: u8,
    ) {
        // Dword 0: Route String (0), Speed, Context Entries
        context.dwords[0] = (speed_to_slot_speed(speed) << 20) | ((context_entries as u32) << 27);

        // Dword 1: Root Hub Port Number
        context.dwords[1] = (root_hub_port as u32) << 16;

        // Dword 2: Interrupter Target (0)
        context.dwords[2] = 0;

        // Dword 3: State (0)
        context.dwords[3] = 0;
    }
}

/// Helper for building Endpoint Context fields.
pub struct EndpointContextBuilder;

impl EndpointContextBuilder {
    pub fn build_control(context: &mut RawContext, max_packet_size: u16, tr_dequeue_phys: u64) {
        // Dword 0: Interval (0), Mult (0), Error Count (3)
        context.dwords[0] = 0;

        // Dword 1: Error Count = 3, EP Type = Control (4), Max Packet Size
        context.dwords[1] = (3 << 1) | (EP_TYPE_CONTROL << 3) | ((max_packet_size as u32) << 16);

        // Dword 2 & 3: TR Dequeue Pointer (with DCS=1)
        context.dwords[2] = (tr_dequeue_phys as u32) | 1;
        context.dwords[3] = (tr_dequeue_phys >> 32) as u32;

        // Dword 4: Average TRB Length (8)
        context.dwords[4] = 8;
    }

    pub fn build_interrupt_in(
        context: &mut RawContext,
        max_packet_size: u16,
        interval: u8,
        tr_dequeue_phys: u64,
    ) {
        // Dword 0: Interval
        context.dwords[0] = (interval as u32) << 16;

        // Dword 1: Error Count = 3, EP Type = Interrupt In (7), Max Packet Size
        context.dwords[1] =
            (3 << 1) | (EP_TYPE_INTERRUPT_IN << 3) | ((max_packet_size as u32) << 16);

        // Dword 2 & 3: TR Dequeue Pointer (with DCS=1)
        context.dwords[2] = (tr_dequeue_phys as u32) | 1;
        context.dwords[3] = (tr_dequeue_phys >> 32) as u32;

        // Dword 4: Average TRB Length (8)
        context.dwords[4] = max_packet_size as u32;
    }
}

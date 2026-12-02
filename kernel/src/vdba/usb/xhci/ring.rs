//! xHCI Transfer Request Block (TRB) Types, Command, Event, and Transfer Rings.
//!
//! Compliant with xHCI Specification Revision 1.2, Section 4.11 and 6.4.

use crate::vdba::error::VdbaResult;
use core::sync::atomic::{compiler_fence, Ordering};

// Standard Ring Sizes (must be power of 2 or properly bounded)
pub const CMD_RING_SIZE: usize = 64;
pub const EVENT_RING_SIZE: usize = 64;
pub const TRANSFER_RING_SIZE: usize = 64;

// TRB Types (xHCI Spec Table 6-91)
pub const TRB_TYPE_NORMAL: u32 = 1;
pub const TRB_TYPE_SETUP_STAGE: u32 = 2;
pub const TRB_TYPE_DATA_STAGE: u32 = 3;
pub const TRB_TYPE_STATUS_STAGE: u32 = 4;
pub const TRB_TYPE_LINK: u32 = 6;
pub const TRB_TYPE_ENABLE_SLOT: u32 = 9;
pub const TRB_TYPE_DISABLE_SLOT: u32 = 10;
pub const TRB_TYPE_ADDRESS_DEVICE: u32 = 11;
pub const TRB_TYPE_CONFIGURE_ENDPOINT: u32 = 12;
pub const TRB_TYPE_EVALUATE_CONTEXT: u32 = 13;
pub const TRB_TYPE_RESET_ENDPOINT: u32 = 14;
pub const TRB_TYPE_STOP_ENDPOINT: u32 = 15;
pub const TRB_TYPE_SET_TR_DEQUEUE: u32 = 16;
pub const TRB_TYPE_RESET_DEVICE: u32 = 17;
pub const TRB_TYPE_NOOP_COMMAND: u32 = 23;
pub const TRB_TYPE_TRANSFER_EVENT: u32 = 32;
pub const TRB_TYPE_COMMAND_COMPLETION: u32 = 33;
pub const TRB_TYPE_PORT_STATUS_CHANGE: u32 = 34;
pub const TRB_TYPE_HOST_CONTROLLER_EVENT: u32 = 37;

// TRB Control Bitfields
pub const TRB_CYCLE: u32 = 1 << 0;
pub const TRB_TOGGLE_CYCLE: u32 = 1 << 1;
pub const TRB_CHAIN: u32 = 1 << 4;
pub const TRB_IOC: u32 = 1 << 5;
pub const TRB_IDT: u32 = 1 << 6;
pub const TRB_DIR_IN: u32 = 1 << 16;
pub const TRB_BSR: u32 = 1 << 9; // Block Set Address Request

// xHCI Completion Codes (xHCI Spec Table 6-90)
pub const COMP_INVALID: u32 = 0;
pub const COMP_SUCCESS: u32 = 1;
pub const COMP_DATA_BUFFER_ERROR: u32 = 2;
pub const COMP_BABBLE_DETECTED: u32 = 3;
pub const COMP_USB_TRANSACTION_ERROR: u32 = 4;
pub const COMP_TRB_ERROR: u32 = 5;
pub const COMP_STALL_ERROR: u32 = 6;
pub const COMP_RESOURCE_ERROR: u32 = 7;
pub const COMP_BANDWIDTH_ERROR: u32 = 8;
pub const COMP_NO_SLOTS_AVAILABLE: u32 = 9;
pub const COMP_SLOT_NOT_ENABLED: u32 = 11;
pub const COMP_ENDPOINT_NOT_ENABLED: u32 = 12;
pub const COMP_SHORT_PACKET: u32 = 13;
pub const COMP_EVENT_RING_FULL: u32 = 21;
pub const COMP_COMMAND_RING_STOPPED: u32 = 24;
pub const COMP_COMMAND_ABORTED: u32 = 25;

/// 16-byte Transfer Request Block (TRB).
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trb {
    pub parameter: u64,
    pub status: u32,
    pub control: u32,
}

impl Trb {
    pub const fn empty() -> Self {
        Self {
            parameter: 0,
            status: 0,
            control: 0,
        }
    }

    /// Construct a TRB with explicit parameter, status, and control dwords.
    pub const fn new(parameter: u64, status: u32, control: u32) -> Self {
        Self {
            parameter,
            status,
            control,
        }
    }

    /// Extract the TRB type (bits [15:10] of control).
    #[inline]
    pub const fn trb_type(&self) -> u32 {
        (self.control >> 10) & 0x3F
    }

    /// Extract the cycle bit (bit 0 of control).
    #[inline]
    pub const fn cycle_bit(&self) -> u32 {
        self.control & 1
    }

    /// Extract the completion code from an Event TRB (bits [31:24] of status).
    #[inline]
    pub const fn completion_code(&self) -> u32 {
        (self.status >> 24) & 0xFF
    }

    /// Extract the slot ID from an Event TRB or Command TRB (bits [31:24] of control).
    #[inline]
    pub const fn slot_id(&self) -> u8 {
        ((self.control >> 24) & 0xFF) as u8
    }

    /// Extract the endpoint ID from an Event TRB (bits [20:16] of control).
    #[inline]
    pub const fn endpoint_id(&self) -> u8 {
        ((self.control >> 16) & 0x1F) as u8
    }

    /// Build a Link TRB pointing to `target_phys` with optional toggle cycle (`TC`).
    pub const fn link(target_phys: u64, toggle_cycle: bool, cycle_state: bool) -> Self {
        let mut control = (TRB_TYPE_LINK << 10) | (cycle_state as u32);
        if toggle_cycle {
            control |= TRB_TOGGLE_CYCLE;
        }
        Self {
            parameter: target_phys,
            status: 0,
            control,
        }
    }
}

/// Event Ring Segment Table Entry (16 bytes).
#[repr(C, align(64))]
#[derive(Debug, Clone, Copy)]
pub struct ErstEntry {
    pub ring_segment_base_address: u64,
    pub ring_segment_size: u32,
    pub reserved: u32,
}

/// Command Ring managing Host Controller command submission.
pub struct CommandRing {
    pub trbs: &'static mut [Trb],
    pub phys_base: u64,
    pub size: usize,
    pub enqueue_index: usize,
    pub cycle_state: bool,
}

impl CommandRing {
    pub fn new(trbs: &'static mut [Trb], phys_base: u64) -> Self {
        let size = trbs.len();
        // Setup Link TRB at the end of the ring pointing back to the beginning
        let link_trb = Trb::link(phys_base, true, true);
        trbs[size - 1] = link_trb;

        Self {
            trbs,
            phys_base,
            size,
            enqueue_index: 0,
            cycle_state: true,
        }
    }

    /// Enqueue a command TRB and return its physical memory address.
    pub fn enqueue(&mut self, mut trb: Trb) -> VdbaResult<u64> {
        let idx = self.enqueue_index;
        let trb_phys = self.phys_base + (idx as u64 * 16);

        // Apply current producer cycle bit
        trb.control = (trb.control & !1) | (self.cycle_state as u32);
        self.trbs[idx] = trb;
        compiler_fence(Ordering::SeqCst);

        self.enqueue_index += 1;
        if self.enqueue_index == self.size - 1 {
            // Update Link TRB with current cycle bit
            let link = Trb::link(self.phys_base, true, self.cycle_state);
            self.trbs[self.size - 1] = link;
            compiler_fence(Ordering::SeqCst);

            // Wrap around and toggle cycle bit
            self.enqueue_index = 0;
            self.cycle_state = !self.cycle_state;
        }

        Ok(trb_phys)
    }
}

/// Transfer Ring managing endpoint transfers (Endpoint 0 or Interrupt/Bulk Endpoints).
pub struct TransferRing {
    pub trbs: &'static mut [Trb],
    pub phys_base: u64,
    pub size: usize,
    pub enqueue_index: usize,
    pub cycle_state: bool,
}

impl TransferRing {
    pub fn new(trbs: &'static mut [Trb], phys_base: u64) -> Self {
        let size = trbs.len();
        let link_trb = Trb::link(phys_base, true, true);
        trbs[size - 1] = link_trb;

        Self {
            trbs,
            phys_base,
            size,
            enqueue_index: 0,
            cycle_state: true,
        }
    }

    /// Enqueue a transfer TRB.
    pub fn enqueue(&mut self, mut trb: Trb) -> VdbaResult<u64> {
        let idx = self.enqueue_index;
        let trb_phys = self.phys_base + (idx as u64 * 16);

        trb.control = (trb.control & !1) | (self.cycle_state as u32);
        self.trbs[idx] = trb;
        compiler_fence(Ordering::SeqCst);

        self.enqueue_index += 1;
        if self.enqueue_index == self.size - 1 {
            let link = Trb::link(self.phys_base, true, self.cycle_state);
            self.trbs[self.size - 1] = link;
            compiler_fence(Ordering::SeqCst);

            self.enqueue_index = 0;
            self.cycle_state = !self.cycle_state;
        }

        Ok(trb_phys)
    }
}

/// Event Ring managing completion events from the controller.
pub struct EventRing {
    pub trbs: &'static [Trb],
    pub phys_base: u64,
    pub size: usize,
    pub dequeue_index: usize,
    pub cycle_state: bool,
}

impl EventRing {
    pub fn new(trbs: &'static [Trb], phys_base: u64) -> Self {
        let size = trbs.len();
        Self {
            trbs,
            phys_base,
            size,
            dequeue_index: 0,
            cycle_state: true,
        }
    }

    /// Returns true if an event TRB is available at the current dequeue pointer.
    pub fn has_event(&self) -> bool {
        let current_trb = &self.trbs[self.dequeue_index];
        current_trb.cycle_bit() == (self.cycle_state as u32)
    }

    /// Pop the next completion event from the Event Ring.
    pub fn dequeue(&mut self) -> Option<(Trb, u64)> {
        if !self.has_event() {
            return None;
        }

        let idx = self.dequeue_index;
        let event = self.trbs[idx];
        let erdp = self.phys_base + (idx as u64 * 16);

        self.dequeue_index += 1;
        if self.dequeue_index == self.size {
            self.dequeue_index = 0;
            self.cycle_state = !self.cycle_state;
        }

        Some((event, erdp))
    }
}

//! PS/2 Mouse Driver, 3-Byte Packet Decoder, and Mouse Event Translation.
//!
//! Handles auxiliary PS/2 mouse interface packets, tracks button states, and
//! produces signed relative (dx, dy) movement events.

use core::sync::atomic::{AtomicUsize, Ordering};

/// Unified Mouse Event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MouseEvent {
    pub left_button: bool,
    pub right_button: bool,
    pub middle_button: bool,
    pub dx: i16,
    pub dy: i16,
    pub x_overflow: bool,
    pub y_overflow: bool,
}

pub const MOUSE_BUFFER_SIZE: usize = 128;
static mut MOUSE_EVENT_BUFFER: [MouseEvent; MOUSE_BUFFER_SIZE] = [MouseEvent {
    left_button: false,
    right_button: false,
    middle_button: false,
    dx: 0,
    dy: 0,
    x_overflow: false,
    y_overflow: false,
}; MOUSE_BUFFER_SIZE];

static MOUSE_HEAD: AtomicUsize = AtomicUsize::new(0);
static MOUSE_TAIL: AtomicUsize = AtomicUsize::new(0);

// Packet assembly state
static mut PACKET_INDEX: u8 = 0;
static mut PACKET_BYTES: [u8; 3] = [0; 3];

/// Process a raw mouse packet byte from the IRQ12 ISR.
#[inline]
pub fn handle_packet_byte(byte: u8) {
    unsafe {
        match PACKET_INDEX {
            0 => {
                // Byte 0 must have bit 3 set to 1 in standard PS/2 mouse protocol
                if (byte & 0x08) != 0 {
                    PACKET_BYTES[0] = byte;
                    PACKET_INDEX = 1;
                }
            }
            1 => {
                PACKET_BYTES[1] = byte;
                PACKET_INDEX = 2;
            }
            2 => {
                PACKET_BYTES[2] = byte;
                PACKET_INDEX = 0;

                if let Some(event) =
                    decode_mouse_packet(PACKET_BYTES[0], PACKET_BYTES[1], PACKET_BYTES[2])
                {
                    push_mouse_event(event);
                }
            }
            _ => {
                PACKET_INDEX = 0;
            }
        }
    }
}

/// Push a decoded mouse event into the circular buffer.
pub fn push_mouse_event(event: MouseEvent) {
    let head = MOUSE_HEAD.load(Ordering::Relaxed);
    let tail = MOUSE_TAIL.load(Ordering::Relaxed);
    let next = (head + 1) % MOUSE_BUFFER_SIZE;
    if next != tail {
        unsafe {
            MOUSE_EVENT_BUFFER[head] = event;
        }
        MOUSE_HEAD.store(next, Ordering::Release);
    }
}

/// Pop a decoded mouse event from the circular buffer.
pub fn poll_mouse_event() -> Option<MouseEvent> {
    let head = MOUSE_HEAD.load(Ordering::Acquire);
    let tail = MOUSE_TAIL.load(Ordering::Relaxed);
    if head == tail {
        None
    } else {
        let event = unsafe { MOUSE_EVENT_BUFFER[tail] };
        MOUSE_TAIL.store((tail + 1) % MOUSE_BUFFER_SIZE, Ordering::Relaxed);
        Some(event)
    }
}

/// Pure helper translating 3-byte standard PS/2 packet into `MouseEvent`.
pub fn decode_mouse_packet(b0: u8, b1: u8, b2: u8) -> Option<MouseEvent> {
    // Bit 3 of b0 must be 1
    if (b0 & 0x08) == 0 {
        return None;
    }

    let left = (b0 & 0x01) != 0;
    let right = (b0 & 0x02) != 0;
    let middle = (b0 & 0x04) != 0;

    let x_sign = (b0 & 0x10) != 0;
    let y_sign = (b0 & 0x20) != 0;

    let x_overflow = (b0 & 0x40) != 0;
    let y_overflow = (b0 & 0x80) != 0;

    let dx = if x_sign {
        (b1 as i16) | !0xFF
    } else {
        b1 as i16
    };

    let dy = if y_sign {
        (b2 as i16) | !0xFF
    } else {
        b2 as i16
    };

    Some(MouseEvent {
        left_button: left,
        right_button: right,
        middle_button: middle,
        dx,
        dy,
        x_overflow,
        y_overflow,
    })
}

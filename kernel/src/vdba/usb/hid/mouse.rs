//! USB HID Mouse Driver and Report Translation.
//!
//! Compliant with USB HID 1.11 Spec (Boot Mouse Protocol).

use crate::vdba::input::{push_event, InputEvent, MouseEvent};

// Standard USB Mouse Buttons
pub const USB_MOUSE_BTN_LEFT: u8 = 1 << 0;
pub const USB_MOUSE_BTN_RIGHT: u8 = 1 << 1;
pub const USB_MOUSE_BTN_MIDDLE: u8 = 1 << 2;

/// State tracker for a USB HID mouse.
pub struct UsbMouseState {
    pub prev_buttons: u8,
}

impl UsbMouseState {
    pub const fn new() -> Self {
        Self { prev_buttons: 0 }
    }

    /// Process a standard 3-byte or 4-byte USB boot mouse report and push a MouseEvent.
    pub fn process_report(&mut self, report: &[u8]) {
        if report.len() < 3 {
            return;
        }

        let buttons = report[0] & 0x07;
        let dx = report[1] as i8 as i16;
        let dy = report[2] as i8 as i16;

        let ev = MouseEvent {
            left_button: (buttons & USB_MOUSE_BTN_LEFT) != 0,
            right_button: (buttons & USB_MOUSE_BTN_RIGHT) != 0,
            middle_button: (buttons & USB_MOUSE_BTN_MIDDLE) != 0,
            dx,
            dy: -dy,
            x_overflow: false,
            y_overflow: false,
        };

        self.prev_buttons = buttons;
        push_event(InputEvent::Mouse(ev));
    }
}

impl Default for UsbMouseState {
    fn default() -> Self {
        Self::new()
    }
}

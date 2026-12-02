//! USB HID Keyboard Driver and Usage Page (0x07) Scancode Translation.
//!
//! Compliant with USB HID 1.11 Spec and USB HID Usage Tables 1.22.

use crate::vdba::input::{push_event, InputEvent, KeyCode, KeyEvent, KeyState, Modifiers};

// Standard USB HID Modifiers Bitmask (Byte 0 of Boot Keyboard Report)
pub const HID_MOD_LCTRL: u8 = 1 << 0;
pub const HID_MOD_LSHIFT: u8 = 1 << 1;
pub const HID_MOD_LALT: u8 = 1 << 2;
pub const HID_MOD_LGUI: u8 = 1 << 3;
pub const HID_MOD_RCTRL: u8 = 1 << 4;
pub const HID_MOD_RSHIFT: u8 = 1 << 5;
pub const HID_MOD_RALT: u8 = 1 << 6;
pub const HID_MOD_RGUI: u8 = 1 << 7;

/// Convert a USB HID Usage Code (Page 0x07) to the VDBA KeyCode.
pub fn hid_usage_to_keycode(usage: u8) -> Option<KeyCode> {
    match usage {
        0x04 => Some(KeyCode::A),
        0x05 => Some(KeyCode::B),
        0x06 => Some(KeyCode::C),
        0x07 => Some(KeyCode::D),
        0x08 => Some(KeyCode::E),
        0x09 => Some(KeyCode::F),
        0x0A => Some(KeyCode::G),
        0x0B => Some(KeyCode::H),
        0x0C => Some(KeyCode::I),
        0x0D => Some(KeyCode::J),
        0x0E => Some(KeyCode::K),
        0x0F => Some(KeyCode::L),
        0x10 => Some(KeyCode::M),
        0x11 => Some(KeyCode::N),
        0x12 => Some(KeyCode::O),
        0x13 => Some(KeyCode::P),
        0x14 => Some(KeyCode::Q),
        0x15 => Some(KeyCode::R),
        0x16 => Some(KeyCode::S),
        0x17 => Some(KeyCode::T),
        0x18 => Some(KeyCode::U),
        0x19 => Some(KeyCode::V),
        0x1A => Some(KeyCode::W),
        0x1B => Some(KeyCode::X),
        0x1C => Some(KeyCode::Y),
        0x1D => Some(KeyCode::Z),

        0x1E => Some(KeyCode::Key1),
        0x1F => Some(KeyCode::Key2),
        0x20 => Some(KeyCode::Key3),
        0x21 => Some(KeyCode::Key4),
        0x22 => Some(KeyCode::Key5),
        0x23 => Some(KeyCode::Key6),
        0x24 => Some(KeyCode::Key7),
        0x25 => Some(KeyCode::Key8),
        0x26 => Some(KeyCode::Key9),
        0x27 => Some(KeyCode::Key0),

        0x28 => Some(KeyCode::Enter),
        0x29 => Some(KeyCode::Escape),
        0x2A => Some(KeyCode::Backspace),
        0x2B => Some(KeyCode::Tab),
        0x2C => Some(KeyCode::Space),
        0x2D => Some(KeyCode::Minus),
        0x2E => Some(KeyCode::Equal),
        0x2F => Some(KeyCode::LeftBracket),
        0x30 => Some(KeyCode::RightBracket),
        0x31 => Some(KeyCode::Backslash),
        0x33 => Some(KeyCode::Semicolon),
        0x34 => Some(KeyCode::Quote),
        0x35 => Some(KeyCode::Backquote),
        0x36 => Some(KeyCode::Comma),
        0x37 => Some(KeyCode::Period),
        0x38 => Some(KeyCode::Slash),
        0x39 => Some(KeyCode::CapsLock),

        0x3A => Some(KeyCode::F1),
        0x3B => Some(KeyCode::F2),
        0x3C => Some(KeyCode::F3),
        0x3D => Some(KeyCode::F4),
        0x3E => Some(KeyCode::F5),
        0x3F => Some(KeyCode::F6),
        0x40 => Some(KeyCode::F7),
        0x41 => Some(KeyCode::F8),
        0x42 => Some(KeyCode::F9),
        0x43 => Some(KeyCode::F10),
        0x44 => Some(KeyCode::F11),
        0x45 => Some(KeyCode::F12),

        0x4A => Some(KeyCode::Home),
        0x4B => Some(KeyCode::PageUp),
        0x4C => Some(KeyCode::Delete),
        0x4D => Some(KeyCode::End),
        0x4E => Some(KeyCode::PageDown),
        0x4F => Some(KeyCode::Right),
        0x50 => Some(KeyCode::Left),
        0x51 => Some(KeyCode::Down),
        0x52 => Some(KeyCode::Up),

        _ => None,
    }
}

/// Convert HID modifier bitmask to VDBA Modifiers struct.
pub fn hid_modifiers_to_vdba(mods: u8, caps_lock: bool) -> Modifiers {
    Modifiers {
        shift: (mods & (HID_MOD_LSHIFT | HID_MOD_RSHIFT)) != 0,
        ctrl: (mods & (HID_MOD_LCTRL | HID_MOD_RCTRL)) != 0,
        alt: (mods & (HID_MOD_LALT | HID_MOD_RALT)) != 0,
        gui: (mods & (HID_MOD_LGUI | HID_MOD_RGUI)) != 0,
        caps_lock,
        num_lock: false,
        scroll_lock: false,
    }
}

/// State tracker for a USB HID keyboard.
pub struct UsbKeyboardState {
    pub prev_modifiers: u8,
    pub prev_keys: [u8; 6],
    pub caps_lock: bool,
}

impl UsbKeyboardState {
    pub const fn new() -> Self {
        Self {
            prev_modifiers: 0,
            prev_keys: [0; 6],
            caps_lock: false,
        }
    }

    /// Process a standard 8-byte USB boot keyboard report and push events to the unified input queue.
    pub fn process_report(&mut self, report: &[u8]) {
        if report.len() < 8 {
            return;
        }

        let curr_modifiers = report[0];
        let curr_keys = [
            report[2], report[3], report[4], report[5], report[6], report[7],
        ];

        // 1. Check for modifier key changes (Left/Right Shift, Ctrl, Alt, Gui)
        let mod_diff = curr_modifiers ^ self.prev_modifiers;
        if mod_diff != 0 {
            if mod_diff & HID_MOD_LSHIFT != 0 {
                let pressed = curr_modifiers & HID_MOD_LSHIFT != 0;
                let ev = KeyEvent {
                    code: KeyCode::LeftShift,
                    state: if pressed {
                        KeyState::Pressed
                    } else {
                        KeyState::Released
                    },
                    modifiers: hid_modifiers_to_vdba(curr_modifiers, self.caps_lock),
                    ascii: None,
                };
                push_event(InputEvent::Key(ev));
            }
            if mod_diff & HID_MOD_RSHIFT != 0 {
                let pressed = curr_modifiers & HID_MOD_RSHIFT != 0;
                let ev = KeyEvent {
                    code: KeyCode::RightShift,
                    state: if pressed {
                        KeyState::Pressed
                    } else {
                        KeyState::Released
                    },
                    modifiers: hid_modifiers_to_vdba(curr_modifiers, self.caps_lock),
                    ascii: None,
                };
                push_event(InputEvent::Key(ev));
            }
            if mod_diff & (HID_MOD_LCTRL | HID_MOD_RCTRL) != 0 {
                let pressed = curr_modifiers & (HID_MOD_LCTRL | HID_MOD_RCTRL) != 0;
                let ev = KeyEvent {
                    code: KeyCode::LeftCtrl,
                    state: if pressed {
                        KeyState::Pressed
                    } else {
                        KeyState::Released
                    },
                    modifiers: hid_modifiers_to_vdba(curr_modifiers, self.caps_lock),
                    ascii: None,
                };
                push_event(InputEvent::Key(ev));
            }
            if mod_diff & (HID_MOD_LALT | HID_MOD_RALT) != 0 {
                let pressed = curr_modifiers & (HID_MOD_LALT | HID_MOD_RALT) != 0;
                let ev = KeyEvent {
                    code: KeyCode::LeftAlt,
                    state: if pressed {
                        KeyState::Pressed
                    } else {
                        KeyState::Released
                    },
                    modifiers: hid_modifiers_to_vdba(curr_modifiers, self.caps_lock),
                    ascii: None,
                };
                push_event(InputEvent::Key(ev));
            }
        }

        // 2. Identify released keys (in prev_keys but not in curr_keys)
        for &prev_key in &self.prev_keys {
            if prev_key != 0 && !curr_keys.contains(&prev_key) {
                if let Some(code) = hid_usage_to_keycode(prev_key) {
                    let ev = KeyEvent {
                        code,
                        state: KeyState::Released,
                        modifiers: hid_modifiers_to_vdba(curr_modifiers, self.caps_lock),
                        ascii: None,
                    };
                    push_event(InputEvent::Key(ev));
                }
            }
        }

        // 3. Identify newly pressed keys (in curr_keys but not in prev_keys)
        for &curr_key in &curr_keys {
            if curr_key != 0 && !self.prev_keys.contains(&curr_key) {
                // Ignore error rollover states (0x01..0x03)
                if curr_key >= 0x04 {
                    if curr_key == 0x39 {
                        // CapsLock toggle
                        self.caps_lock = !self.caps_lock;
                    }
                    if let Some(code) = hid_usage_to_keycode(curr_key) {
                        let modifiers = hid_modifiers_to_vdba(curr_modifiers, self.caps_lock);
                        let ascii = crate::vdba::ps2::keycode_to_ascii(code, &modifiers);
                        let ev = KeyEvent {
                            code,
                            state: KeyState::Pressed,
                            modifiers,
                            ascii,
                        };
                        push_event(InputEvent::Key(ev));
                    }
                }
            }
        }

        self.prev_modifiers = curr_modifiers;
        self.prev_keys = curr_keys;
    }
}

impl Default for UsbKeyboardState {
    fn default() -> Self {
        Self::new()
    }
}

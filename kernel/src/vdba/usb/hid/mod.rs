//! USB Human Interface Device (HID) Subsystem.
//!
//! Provides HID keyboard and mouse support with native VeyOS InputEvent translation.

pub mod keyboard;
pub mod mouse;

pub use keyboard::{hid_usage_to_keycode, UsbKeyboardState};
pub use mouse::UsbMouseState;

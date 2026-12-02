//! VDBA USB Subsystem.
//!
//! Provides modular USB Host Controller (xHCI), device management, descriptor parsing,
//! and USB HID (Keyboard & Mouse) input translation for VeyOS.

pub mod descriptor;
pub mod device;
pub mod endpoint;
pub mod hid;
pub mod host;
pub mod tests;
pub mod transfer;
pub mod xhci;

pub use descriptor::{
    ConfigurationDescriptor, DeviceDescriptor, EndpointDescriptor, HidDescriptor,
    InterfaceDescriptor, ParsedConfiguration, ParsedInterface,
};
pub use device::{UsbDevice, UsbDeviceAddress, UsbSetupPacket, UsbSpeed};
pub use endpoint::{UsbDirection, UsbEndpoint, UsbTransferType};
pub use hid::{UsbKeyboardState, UsbMouseState};
pub use host::UsbHostController;
pub use transfer::{UsbTransfer, UsbTransferStatus};
pub use xhci::{is_keyboard_available, is_mouse_available, poll, XhciDriver, XhciInfo};

use crate::vdba::error::VdbaResult;

/// Initialize the VDBA USB subsystem, run self-tests, probe host controllers, and enumerate devices.
pub fn init() -> VdbaResult<()> {
    crate::serial_write(b"[VDBA:USB] Initializing USB subsystem...\r\n");

    // 1. Run hardware-independent self-tests first
    tests::run_selftests();

    // 2. Initialize xHCI Host Controller Driver and enumerate root hub devices
    if let Err(error) = xhci::init() {
        crate::serial_write(b"[VDBA:USB] xHCI initialization failed: ");
        crate::serial_write(error.as_str().as_bytes());
        crate::serial_write(b"\r\n");
    }

    Ok(())
}

/// Returns true if the USB subsystem is initialized.
pub fn is_initialized() -> bool {
    xhci::is_initialized()
}

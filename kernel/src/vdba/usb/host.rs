//! USB Host Controller Interface Trait.
//!
//! Provides abstract methods implemented by USB host controllers (xHCI, etc.).

use crate::vdba::error::VdbaResult;
use crate::vdba::usb::device::{UsbSetupPacket, UsbSpeed};
use crate::vdba::usb::endpoint::UsbEndpoint;

/// Common interface for USB Host Controllers.
pub trait UsbHostController {
    /// Return the human-readable controller name.
    fn name(&self) -> &'static str;

    /// Reset a specific root port and return the negotiated device speed.
    fn reset_port(&mut self, port_id: u8) -> VdbaResult<UsbSpeed>;

    /// Submit a synchronous Control Transfer to Endpoint 0 of a given device slot.
    fn control_transfer(
        &mut self,
        slot_id: u8,
        setup: UsbSetupPacket,
        data: Option<&mut [u8]>,
    ) -> VdbaResult<usize>;

    /// Submit an asynchronous or polled Interrupt/Bulk transfer on a specific endpoint.
    fn submit_transfer(
        &mut self,
        slot_id: u8,
        endpoint: UsbEndpoint,
        buffer_phys: u64,
        length: usize,
    ) -> VdbaResult<()>;

    /// Poll controller event rings and transfer completions.
    fn poll_events(&mut self) -> VdbaResult<()>;
}

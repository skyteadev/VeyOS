//! USB Transfer Layer and Request Status.
//!
//! Provides transfer structures for Control, Interrupt, and Bulk transactions.

use crate::vdba::usb::device::UsbSetupPacket;
use crate::vdba::usb::endpoint::UsbEndpoint;

/// Status outcome of a completed USB Transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbTransferStatus {
    Success,
    Stalled,
    DataBufferError,
    BabbleDetected,
    TransactionError,
    Timeout,
    Cancelled,
}

/// Generic USB Transfer descriptor.
#[derive(Debug)]
pub struct UsbTransfer<'a> {
    pub endpoint: UsbEndpoint,
    pub setup: Option<UsbSetupPacket>,
    pub buffer: Option<&'a mut [u8]>,
    pub bytes_transferred: usize,
    pub status: UsbTransferStatus,
}

impl<'a> UsbTransfer<'a> {
    /// Create a new Control Transfer request.
    pub fn control(
        endpoint: UsbEndpoint,
        setup: UsbSetupPacket,
        buffer: Option<&'a mut [u8]>,
    ) -> Self {
        Self {
            endpoint,
            setup: Some(setup),
            buffer,
            bytes_transferred: 0,
            status: UsbTransferStatus::Success,
        }
    }

    /// Create a new Interrupt or Bulk Transfer request.
    pub fn data(endpoint: UsbEndpoint, buffer: &'a mut [u8]) -> Self {
        Self {
            endpoint,
            setup: None,
            buffer: Some(buffer),
            bytes_transferred: 0,
            status: UsbTransferStatus::Success,
        }
    }
}

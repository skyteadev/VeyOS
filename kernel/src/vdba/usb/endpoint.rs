//! USB Endpoint Abstractions and Transfer Types.
//!
//! Provides hardware-independent representations of USB logical endpoints,
//! transfer types, directions, and packet constraints.

use crate::vdba::usb::descriptor::EndpointDescriptor;

/// USB Transfer Direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbDirection {
    Out, // Host to Device
    In,  // Device to Host
}

/// USB Transfer Type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbTransferType {
    Control,
    Isochronous,
    Bulk,
    Interrupt,
}

impl UsbTransferType {
    pub const fn from_attributes(attr: u8) -> Self {
        match attr & 0x03 {
            0 => Self::Control,
            1 => Self::Isochronous,
            2 => Self::Bulk,
            3 => Self::Interrupt,
            _ => unreachable!(),
        }
    }
}

/// Hardware-independent representation of an active USB Endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbEndpoint {
    pub number: u8,
    pub direction: UsbDirection,
    pub transfer_type: UsbTransferType,
    pub max_packet_size: u16,
    pub interval: u8,
}

impl UsbEndpoint {
    /// Create a standard default Control Endpoint 0.
    pub const fn default_control(max_packet_size: u16) -> Self {
        Self {
            number: 0,
            direction: UsbDirection::Out,
            transfer_type: UsbTransferType::Control,
            max_packet_size,
            interval: 0,
        }
    }

    /// Construct a UsbEndpoint from an EndpointDescriptor.
    pub fn from_descriptor(desc: &EndpointDescriptor) -> Self {
        let direction = if desc.is_in() {
            UsbDirection::In
        } else {
            UsbDirection::Out
        };

        Self {
            number: desc.endpoint_number(),
            direction,
            transfer_type: UsbTransferType::from_attributes(desc.attributes),
            max_packet_size: desc.max_packet_size & 0x07FF, // Mask bits [10:0]
            interval: desc.interval,
        }
    }
}

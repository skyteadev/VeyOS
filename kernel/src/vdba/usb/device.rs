//! USB Device Abstractions, Speed, and Setup Packets.
//!
//! Provides device metadata, bus address, speed classifications, and standard
//! 8-byte SETUP packets for Control Transfers (USB 2.0 Spec Section 9.3).

use crate::vdba::device::DeviceId;
use crate::vdba::usb::descriptor::DeviceDescriptor;

/// USB Device Operating Speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbSpeed {
    Full,      // USB 1.1 (12 Mbps)
    Low,       // USB 1.1 (1.5 Mbps)
    High,      // USB 2.0 (480 Mbps)
    Super,     // USB 3.0 (5 Gbps)
    SuperPlus, // USB 3.1+ (10+ Gbps)
}

impl UsbSpeed {
    /// Return the string representation of the USB speed.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Full => "Full-Speed (12 Mbps)",
            Self::Low => "Low-Speed (1.5 Mbps)",
            Self::High => "High-Speed (480 Mbps)",
            Self::Super => "SuperSpeed (5 Gbps)",
            Self::SuperPlus => "SuperSpeedPlus (10 Gbps)",
        }
    }

    /// Return the standard default maximum packet size for Endpoint 0 at this speed.
    pub const fn default_ep0_max_packet_size(&self) -> u16 {
        match self {
            Self::Low => 8,
            Self::Full => 64,
            Self::High => 64,
            Self::Super | Self::SuperPlus => 512,
        }
    }
}

/// USB Bus Device Address (1..127).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UsbDeviceAddress(pub u8);

/// Standard 8-byte USB Setup Packet for Control Transfers.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbSetupPacket {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

impl UsbSetupPacket {
    pub const SIZE: usize = 8;

    // Standard Request Types
    pub const TYPE_STANDARD: u8 = 0 << 5;
    pub const TYPE_CLASS: u8 = 1 << 5;
    pub const TYPE_VENDOR: u8 = 2 << 5;

    // Standard Recipients
    pub const RECIPIENT_DEVICE: u8 = 0;
    pub const RECIPIENT_INTERFACE: u8 = 1;
    pub const RECIPIENT_ENDPOINT: u8 = 2;
    pub const RECIPIENT_OTHER: u8 = 3;

    // Standard Directions
    pub const DIR_HOST_TO_DEVICE: u8 = 0 << 7;
    pub const DIR_DEVICE_TO_HOST: u8 = 1 << 7;

    // Standard Requests (USB 2.0 Table 9-4)
    pub const GET_STATUS: u8 = 0;
    pub const CLEAR_FEATURE: u8 = 1;
    pub const SET_FEATURE: u8 = 3;
    pub const SET_ADDRESS: u8 = 5;
    pub const GET_DESCRIPTOR: u8 = 6;
    pub const SET_DESCRIPTOR: u8 = 7;
    pub const GET_CONFIGURATION: u8 = 8;
    pub const SET_CONFIGURATION: u8 = 9;
    pub const GET_INTERFACE: u8 = 10;
    pub const SET_INTERFACE: u8 = 11;
    pub const SYNCH_FRAME: u8 = 12;

    // HID Class Requests (HID 1.11 Spec Section 7.2)
    pub const HID_GET_REPORT: u8 = 0x01;
    pub const HID_GET_IDLE: u8 = 0x02;
    pub const HID_GET_PROTOCOL: u8 = 0x03;
    pub const HID_SET_REPORT: u8 = 0x09;
    pub const HID_SET_IDLE: u8 = 0x0A;
    pub const HID_SET_PROTOCOL: u8 = 0x0B;

    /// Build a standard GET_DESCRIPTOR request.
    pub const fn get_descriptor(desc_type: u8, desc_index: u8, length: u16) -> Self {
        Self {
            request_type: Self::DIR_DEVICE_TO_HOST | Self::TYPE_STANDARD | Self::RECIPIENT_DEVICE,
            request: Self::GET_DESCRIPTOR,
            value: ((desc_type as u16) << 8) | (desc_index as u16),
            index: 0,
            length,
        }
    }

    /// Build a standard SET_CONFIGURATION request.
    pub const fn set_configuration(config_value: u8) -> Self {
        Self {
            request_type: Self::DIR_HOST_TO_DEVICE | Self::TYPE_STANDARD | Self::RECIPIENT_DEVICE,
            request: Self::SET_CONFIGURATION,
            value: config_value as u16,
            index: 0,
            length: 0,
        }
    }

    /// Build a HID SET_PROTOCOL request (protocol: 0 = Boot, 1 = Report).
    pub const fn hid_set_protocol(interface_num: u8, protocol: u8) -> Self {
        Self {
            request_type: Self::DIR_HOST_TO_DEVICE | Self::TYPE_CLASS | Self::RECIPIENT_INTERFACE,
            request: Self::HID_SET_PROTOCOL,
            value: protocol as u16,
            index: interface_num as u16,
            length: 0,
        }
    }

    /// Build a HID SET_IDLE request (duration: 0 = report on state change only).
    pub const fn hid_set_idle(interface_num: u8, duration: u8, report_id: u8) -> Self {
        Self {
            request_type: Self::DIR_HOST_TO_DEVICE | Self::TYPE_CLASS | Self::RECIPIENT_INTERFACE,
            request: Self::HID_SET_IDLE,
            value: ((duration as u16) << 8) | (report_id as u16),
            index: interface_num as u16,
            length: 0,
        }
    }
}

/// Generic USB Device representation.
#[derive(Debug, Clone, Copy)]
pub struct UsbDevice {
    pub device_id: DeviceId,
    pub address: UsbDeviceAddress,
    pub port_id: u8,
    pub slot_id: u8,
    pub speed: UsbSpeed,
    pub vendor_id: u16,
    pub product_id: u16,
    pub device_class: u8,
    pub device_subclass: u8,
    pub device_protocol: u8,
    pub max_packet_size0: u16,
    pub is_configured: bool,
}

impl UsbDevice {
    /// Create a new UsbDevice from an enumerated DeviceDescriptor and controller slot.
    pub fn new(
        device_id: DeviceId,
        address: UsbDeviceAddress,
        port_id: u8,
        slot_id: u8,
        speed: UsbSpeed,
        desc: &DeviceDescriptor,
    ) -> Self {
        Self {
            device_id,
            address,
            port_id,
            slot_id,
            speed,
            vendor_id: desc.vendor_id,
            product_id: desc.product_id,
            device_class: desc.device_class,
            device_subclass: desc.device_subclass,
            device_protocol: desc.device_protocol,
            max_packet_size0: if speed == UsbSpeed::Super || speed == UsbSpeed::SuperPlus {
                512
            } else if desc.max_packet_size0 == 0 {
                speed.default_ep0_max_packet_size()
            } else {
                desc.max_packet_size0 as u16
            },
            is_configured: false,
        }
    }
}

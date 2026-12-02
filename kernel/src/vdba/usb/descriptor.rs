//! USB Standard and Class-Specific Descriptors and Parser.
//!
//! Provides types and safe parsing routines for USB 2.0 / USB 3.x Device,
//! Configuration, Interface, Endpoint, HID, and String descriptors.

use crate::vdba::error::{VdbaError, VdbaResult};

/// Standard USB Descriptor Types (USB 2.0 Spec Table 9-5).
pub const DESC_TYPE_DEVICE: u8 = 1;
pub const DESC_TYPE_CONFIGURATION: u8 = 2;
pub const DESC_TYPE_STRING: u8 = 3;
pub const DESC_TYPE_INTERFACE: u8 = 4;
pub const DESC_TYPE_ENDPOINT: u8 = 5;
pub const DESC_TYPE_DEVICE_QUALIFIER: u8 = 6;
pub const DESC_TYPE_OTHER_SPEED_CONFIG: u8 = 7;
pub const DESC_TYPE_INTERFACE_POWER: u8 = 8;
pub const DESC_TYPE_OTG: u8 = 9;
pub const DESC_TYPE_DEBUG: u8 = 10;
pub const DESC_TYPE_INTERFACE_ASSOCIATION: u8 = 11;
pub const DESC_TYPE_BOS: u8 = 15;
pub const DESC_TYPE_DEVICE_CAPABILITY: u8 = 16;
pub const DESC_TYPE_HID: u8 = 0x21;
pub const DESC_TYPE_HID_REPORT: u8 = 0x22;
pub const DESC_TYPE_HID_PHYSICAL: u8 = 0x23;
pub const DESC_TYPE_SS_ENDPOINT_COMPANION: u8 = 0x30;

/// Standard USB Device Classes (USB-IF).
pub const USB_CLASS_PER_INTERFACE: u8 = 0x00;
pub const USB_CLASS_AUDIO: u8 = 0x01;
pub const USB_CLASS_CDC_CONTROL: u8 = 0x02;
pub const USB_CLASS_HID: u8 = 0x03;
pub const USB_CLASS_PHYSICAL: u8 = 0x05;
pub const USB_CLASS_IMAGE: u8 = 0x06;
pub const USB_CLASS_PRINTER: u8 = 0x07;
pub const USB_CLASS_MASS_STORAGE: u8 = 0x08;
pub const USB_CLASS_HUB: u8 = 0x09;
pub const USB_CLASS_CDC_DATA: u8 = 0x0A;
pub const USB_CLASS_SMART_CARD: u8 = 0x0B;
pub const USB_CLASS_SECURITY: u8 = 0x0D;
pub const USB_CLASS_VIDEO: u8 = 0x0E;
pub const USB_CLASS_HEALTHCARE: u8 = 0x0F;
pub const USB_CLASS_AUDIO_VIDEO: u8 = 0x10;
pub const USB_CLASS_BILLBOARD: u8 = 0x11;
pub const USB_CLASS_DIAGNOSTIC: u8 = 0xDC;
pub const USB_CLASS_WIRELESS: u8 = 0xE0;
pub const USB_CLASS_MISC: u8 = 0xEF;
pub const USB_CLASS_APP_SPECIFIC: u8 = 0xFE;
pub const USB_CLASS_VENDOR_SPECIFIC: u8 = 0xFF;

/// HID Subclasses.
pub const HID_SUBCLASS_NONE: u8 = 0;
pub const HID_SUBCLASS_BOOT: u8 = 1;

/// HID Protocols for Boot Subclass.
pub const HID_PROTOCOL_NONE: u8 = 0;
pub const HID_PROTOCOL_KEYBOARD: u8 = 1;
pub const HID_PROTOCOL_MOUSE: u8 = 2;

/// Standard USB 18-byte Device Descriptor.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceDescriptor {
    pub length: u8,
    pub descriptor_type: u8,
    pub bcd_usb: u16,
    pub device_class: u8,
    pub device_subclass: u8,
    pub device_protocol: u8,
    pub max_packet_size0: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub bcd_device: u16,
    pub manufacturer_str_idx: u8,
    pub product_str_idx: u8,
    pub serial_str_idx: u8,
    pub num_configurations: u8,
}

impl DeviceDescriptor {
    pub const SIZE: usize = 18;

    /// Parse a DeviceDescriptor from a raw byte slice with length and type validation.
    pub fn parse(bytes: &[u8]) -> VdbaResult<Self> {
        if bytes.len() < Self::SIZE {
            return Err(VdbaError::InvalidParameter);
        }
        let length = bytes[0];
        let descriptor_type = bytes[1];

        if (length as usize) < Self::SIZE || descriptor_type != DESC_TYPE_DEVICE {
            return Err(VdbaError::InvalidParameter);
        }

        Ok(Self {
            length,
            descriptor_type,
            bcd_usb: u16::from_le_bytes([bytes[2], bytes[3]]),
            device_class: bytes[4],
            device_subclass: bytes[5],
            device_protocol: bytes[6],
            max_packet_size0: bytes[7],
            vendor_id: u16::from_le_bytes([bytes[8], bytes[9]]),
            product_id: u16::from_le_bytes([bytes[10], bytes[11]]),
            bcd_device: u16::from_le_bytes([bytes[12], bytes[13]]),
            manufacturer_str_idx: bytes[14],
            product_str_idx: bytes[15],
            serial_str_idx: bytes[16],
            num_configurations: bytes[17],
        })
    }
}

/// Standard USB 9-byte Configuration Descriptor.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigurationDescriptor {
    pub length: u8,
    pub descriptor_type: u8,
    pub total_length: u16,
    pub num_interfaces: u8,
    pub configuration_value: u8,
    pub configuration_str_idx: u8,
    pub attributes: u8,
    pub max_power: u8,
}

impl ConfigurationDescriptor {
    pub const SIZE: usize = 9;

    /// Parse a ConfigurationDescriptor header.
    pub fn parse(bytes: &[u8]) -> VdbaResult<Self> {
        if bytes.len() < Self::SIZE {
            return Err(VdbaError::InvalidParameter);
        }
        let length = bytes[0];
        let descriptor_type = bytes[1];

        if (length as usize) < Self::SIZE || descriptor_type != DESC_TYPE_CONFIGURATION {
            return Err(VdbaError::InvalidParameter);
        }

        Ok(Self {
            length,
            descriptor_type,
            total_length: u16::from_le_bytes([bytes[2], bytes[3]]),
            num_interfaces: bytes[4],
            configuration_value: bytes[5],
            configuration_str_idx: bytes[6],
            attributes: bytes[7],
            max_power: bytes[8],
        })
    }
}

/// Standard USB 9-byte Interface Descriptor.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InterfaceDescriptor {
    pub length: u8,
    pub descriptor_type: u8,
    pub interface_number: u8,
    pub alternate_setting: u8,
    pub num_endpoints: u8,
    pub interface_class: u8,
    pub interface_subclass: u8,
    pub interface_protocol: u8,
    pub interface_str_idx: u8,
}

impl InterfaceDescriptor {
    pub const SIZE: usize = 9;

    /// Parse an InterfaceDescriptor.
    pub fn parse(bytes: &[u8]) -> VdbaResult<Self> {
        if bytes.len() < Self::SIZE {
            return Err(VdbaError::InvalidParameter);
        }
        let length = bytes[0];
        let descriptor_type = bytes[1];

        if (length as usize) < Self::SIZE || descriptor_type != DESC_TYPE_INTERFACE {
            return Err(VdbaError::InvalidParameter);
        }

        Ok(Self {
            length,
            descriptor_type,
            interface_number: bytes[2],
            alternate_setting: bytes[3],
            num_endpoints: bytes[4],
            interface_class: bytes[5],
            interface_subclass: bytes[6],
            interface_protocol: bytes[7],
            interface_str_idx: bytes[8],
        })
    }
}

/// Standard USB 7-byte Endpoint Descriptor.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndpointDescriptor {
    pub length: u8,
    pub descriptor_type: u8,
    pub endpoint_address: u8,
    pub attributes: u8,
    pub max_packet_size: u16,
    pub interval: u8,
}

impl EndpointDescriptor {
    pub const SIZE: usize = 7;

    /// Parse an EndpointDescriptor.
    pub fn parse(bytes: &[u8]) -> VdbaResult<Self> {
        if bytes.len() < Self::SIZE {
            return Err(VdbaError::InvalidParameter);
        }
        let length = bytes[0];
        let descriptor_type = bytes[1];

        if (length as usize) < Self::SIZE || descriptor_type != DESC_TYPE_ENDPOINT {
            return Err(VdbaError::InvalidParameter);
        }

        Ok(Self {
            length,
            descriptor_type,
            endpoint_address: bytes[2],
            attributes: bytes[3],
            max_packet_size: u16::from_le_bytes([bytes[4], bytes[5]]),
            interval: bytes[6],
        })
    }

    /// Extract the endpoint number (0..15).
    #[inline]
    pub const fn endpoint_number(&self) -> u8 {
        self.endpoint_address & 0x0F
    }

    /// Returns true if this endpoint is IN (device to host).
    #[inline]
    pub const fn is_in(&self) -> bool {
        (self.endpoint_address & 0x80) != 0
    }

    /// Returns true if this endpoint is OUT (host to device).
    #[inline]
    pub const fn is_out(&self) -> bool {
        (self.endpoint_address & 0x80) == 0
    }

    /// Return the transfer type of the endpoint.
    #[inline]
    pub const fn transfer_type(&self) -> u8 {
        self.attributes & 0x03
    }
}

/// USB HID 9-byte Descriptor.
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidDescriptor {
    pub length: u8,
    pub descriptor_type: u8,
    pub bcd_hid: u16,
    pub country_code: u8,
    pub num_descriptors: u8,
    pub report_descriptor_type: u8,
    pub report_descriptor_length: u16,
}

impl HidDescriptor {
    pub const SIZE: usize = 9;

    /// Parse a HidDescriptor.
    pub fn parse(bytes: &[u8]) -> VdbaResult<Self> {
        if bytes.len() < Self::SIZE {
            return Err(VdbaError::InvalidParameter);
        }
        let length = bytes[0];
        let descriptor_type = bytes[1];

        if (length as usize) < Self::SIZE || descriptor_type != DESC_TYPE_HID {
            return Err(VdbaError::InvalidParameter);
        }

        Ok(Self {
            length,
            descriptor_type,
            bcd_hid: u16::from_le_bytes([bytes[2], bytes[3]]),
            country_code: bytes[4],
            num_descriptors: bytes[5],
            report_descriptor_type: bytes[6],
            report_descriptor_length: u16::from_le_bytes([bytes[7], bytes[8]]),
        })
    }
}

/// Parsed Full Configuration Descriptor containing all child interfaces and endpoints.
pub const MAX_INTERFACES_PER_CONFIG: usize = 8;
pub const MAX_ENDPOINTS_PER_INTERFACE: usize = 8;

#[derive(Debug, Clone, Copy)]
pub struct ParsedInterface {
    pub descriptor: InterfaceDescriptor,
    pub hid_descriptor: Option<HidDescriptor>,
    pub endpoints: [Option<EndpointDescriptor>; MAX_ENDPOINTS_PER_INTERFACE],
    pub endpoint_count: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct ParsedConfiguration {
    pub descriptor: ConfigurationDescriptor,
    pub interfaces: [Option<ParsedInterface>; MAX_INTERFACES_PER_CONFIG],
    pub interface_count: usize,
}

impl ParsedConfiguration {
    /// Parse a complete raw configuration descriptor buffer into structured interfaces and endpoints.
    pub fn parse(bytes: &[u8]) -> VdbaResult<Self> {
        let config_desc = ConfigurationDescriptor::parse(bytes)?;
        let total_len = (config_desc.total_length as usize).min(bytes.len());

        let mut parsed = Self {
            descriptor: config_desc,
            interfaces: [None; MAX_INTERFACES_PER_CONFIG],
            interface_count: 0,
        };

        let mut offset = config_desc.length as usize;
        let mut current_iface_idx: Option<usize> = None;

        while offset < total_len {
            if offset + 2 > total_len {
                break;
            }
            let desc_len = bytes[offset] as usize;
            let desc_type = bytes[offset + 1];

            if desc_len == 0 || offset + desc_len > total_len {
                break; // Prevent infinite loop on malformed descriptors
            }

            let desc_bytes = &bytes[offset..offset + desc_len];

            match desc_type {
                DESC_TYPE_INTERFACE => {
                    if parsed.interface_count < MAX_INTERFACES_PER_CONFIG {
                        if let Ok(iface_desc) = InterfaceDescriptor::parse(desc_bytes) {
                            let idx = parsed.interface_count;
                            parsed.interfaces[idx] = Some(ParsedInterface {
                                descriptor: iface_desc,
                                hid_descriptor: None,
                                endpoints: [None; MAX_ENDPOINTS_PER_INTERFACE],
                                endpoint_count: 0,
                            });
                            parsed.interface_count += 1;
                            current_iface_idx = Some(idx);
                        }
                    }
                }
                DESC_TYPE_HID => {
                    if let Some(idx) = current_iface_idx {
                        if let Some(ref mut iface) = parsed.interfaces[idx] {
                            if let Ok(hid_desc) = HidDescriptor::parse(desc_bytes) {
                                iface.hid_descriptor = Some(hid_desc);
                            }
                        }
                    }
                }
                DESC_TYPE_ENDPOINT => {
                    if let Some(idx) = current_iface_idx {
                        if let Some(ref mut iface) = parsed.interfaces[idx] {
                            if iface.endpoint_count < MAX_ENDPOINTS_PER_INTERFACE {
                                if let Ok(ep_desc) = EndpointDescriptor::parse(desc_bytes) {
                                    let ep_idx = iface.endpoint_count;
                                    iface.endpoints[ep_idx] = Some(ep_desc);
                                    iface.endpoint_count += 1;
                                }
                            }
                        }
                    }
                }
                _ => {
                    // Ignore vendor/class-specific descriptors cleanly
                }
            }

            offset += desc_len;
        }

        Ok(parsed)
    }
}

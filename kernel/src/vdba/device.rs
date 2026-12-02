//! VDBA Device model, identification, and classification.

use crate::vdba::error::{VdbaError, VdbaResult};

pub const MAX_DEVICE_NAME_LEN: usize = 32;

/// Primary classification of hardware and virtual devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceClass {
    Block,
    Network,
    Display,
    Input,
    Serial,
    Bus,
    Usb,
    Unknown,
}

impl DeviceClass {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Network => "network",
            Self::Display => "display",
            Self::Input => "input",
            Self::Serial => "serial",
            Self::Bus => "bus",
            Self::Usb => "usb",
            Self::Unknown => "unknown",
        }
    }
}

/// Unique and stable 32-bit Device Identifier in VDBA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct DeviceId(pub u32);

impl DeviceId {
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

/// Hardware topology / interconnect location of the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceLocation {
    Pci { bus: u8, dev: u8, func: u8 },
    Platform,
    Virtual,
    Isa,
}

/// Metadata descriptor associated with each registered device.
#[derive(Debug, Clone, Copy)]
pub struct DeviceMetadata {
    pub id: DeviceId,
    pub name: [u8; MAX_DEVICE_NAME_LEN],
    pub name_len: usize,
    pub class: DeviceClass,
    pub vendor_id: u16,
    pub device_id: u16,
    pub location: DeviceLocation,
}

impl DeviceMetadata {
    pub fn new(
        id: DeviceId,
        name_str: &str,
        class: DeviceClass,
        vendor_id: u16,
        device_id: u16,
        location: DeviceLocation,
    ) -> VdbaResult<Self> {
        let bytes = name_str.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_DEVICE_NAME_LEN {
            return Err(VdbaError::InvalidParameter);
        }

        let mut name = [0u8; MAX_DEVICE_NAME_LEN];
        name[..bytes.len()].copy_from_slice(bytes);

        Ok(Self {
            id,
            name,
            name_len: bytes.len(),
            class,
            vendor_id,
            device_id,
            location,
        })
    }

    pub fn name_as_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("<invalid-utf8>")
    }
}

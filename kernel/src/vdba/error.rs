//! VDBA Error types and result definitions.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VdbaError {
    DeviceNotFound,
    DriverNotFound,
    AlreadyRegistered,
    RegistryFull,
    InvalidParameter,
    IoError,
    Timeout,
    NotSupported,
    OutOfBounds,
    DmaAllocationFailed,
    IrqRegistrationFailed,
    DeviceFault,
    DeviceBusy,
    BufferTooSmall,
}

impl VdbaError {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::DeviceNotFound => "device not found",
            Self::DriverNotFound => "driver not found",
            Self::AlreadyRegistered => "entity already registered",
            Self::RegistryFull => "registry capacity reached",
            Self::InvalidParameter => "invalid parameter",
            Self::IoError => "I/O error",
            Self::Timeout => "operation timed out",
            Self::NotSupported => "operation not supported",
            Self::OutOfBounds => "memory offset out of bounds",
            Self::DmaAllocationFailed => "DMA frame allocation failed",
            Self::IrqRegistrationFailed => "IRQ registration failed",
            Self::DeviceFault => "device hardware fault",
            Self::DeviceBusy => "device is busy",
            Self::BufferTooSmall => "buffer too small",
        }
    }
}

pub type VdbaResult<T> = Result<T, VdbaError>;

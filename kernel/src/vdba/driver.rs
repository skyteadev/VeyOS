//! VDBA Driver trait, lifecycle, and operational states.

use crate::vdba::device::{DeviceClass, DeviceMetadata};
use crate::vdba::error::VdbaResult;

/// Lifecycle states of a VDBA driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverState {
    Unregistered,
    Registered,
    Probed,
    Active,
    Stopped,
    Failed,
}

/// Standardized trait that all VDBA drivers must implement.
pub trait Driver: Send + Sync {
    /// Return the unique static identifier name of this driver.
    fn name(&self) -> &'static str;

    /// Return the device class handled by this driver.
    fn device_class(&self) -> DeviceClass;

    /// Probe whether this driver can support and drive the given device.
    fn probe(&mut self, device: &DeviceMetadata) -> VdbaResult<bool>;

    /// Initialize and attach the driver to the device.
    fn init(&mut self, device: &DeviceMetadata) -> VdbaResult<()>;

    /// Gracefully shutdown and detach the driver.
    fn shutdown(&mut self) -> VdbaResult<()>;
}

//! VDBA Block Device abstraction and legacy adapter layer.

use crate::block::{BlockDevice, BlockError};
use crate::vdba::device::DeviceId;
use crate::vdba::error::{VdbaError, VdbaResult};

/// Standardized VDBA Block Device interface.
pub trait VdbaBlockDevice {
    /// Return the assigned VDBA DeviceId.
    fn device_id(&self) -> DeviceId;

    /// Return the block/sector size in bytes (e.g. 512 or 4096).
    fn sector_size(&self) -> usize;

    /// Return the total number of addressable sectors on the device.
    fn sector_count(&self) -> u64;

    /// Read `count` sectors starting at `lba` into `buf`.
    fn read(&mut self, lba: u64, count: usize, buf: &mut [u8]) -> VdbaResult<()>;

    /// Write `count` sectors starting at `lba` from `buf`.
    fn write(&mut self, lba: u64, count: usize, buf: &[u8]) -> VdbaResult<()>;

    /// Flush any hardware / controller write caches.
    fn flush(&mut self) -> VdbaResult<()> {
        Ok(())
    }
}

/// Generic adapter wrapping any legacy `crate::block::BlockDevice` as a `VdbaBlockDevice`.
pub struct BlockDeviceAdapter<'a, T: BlockDevice> {
    id: DeviceId,
    inner: &'a mut T,
}

impl<'a, T: BlockDevice> BlockDeviceAdapter<'a, T> {
    pub fn new(id: DeviceId, inner: &'a mut T) -> Self {
        Self { id, inner }
    }

    pub fn inner_mut(&mut self) -> &mut T {
        self.inner
    }
}

impl<'a, T: BlockDevice> VdbaBlockDevice for BlockDeviceAdapter<'a, T> {
    fn device_id(&self) -> DeviceId {
        self.id
    }

    fn sector_size(&self) -> usize {
        self.inner.block_size()
    }

    fn sector_count(&self) -> u64 {
        self.inner.block_count()
    }

    fn read(&mut self, lba: u64, count: usize, buf: &mut [u8]) -> VdbaResult<()> {
        self.inner
            .read_blocks(lba, count, buf)
            .map_err(convert_block_error)
    }

    fn write(&mut self, lba: u64, count: usize, buf: &[u8]) -> VdbaResult<()> {
        self.inner
            .write_blocks(lba, count, buf)
            .map_err(convert_block_error)
    }
}

pub fn convert_block_error(err: BlockError) -> VdbaError {
    match err {
        BlockError::InvalidLba => VdbaError::OutOfBounds,
        BlockError::BufferTooSmall => VdbaError::BufferTooSmall,
        BlockError::NotReady => VdbaError::DeviceBusy,
        BlockError::IoError => VdbaError::IoError,
        BlockError::Timeout => VdbaError::Timeout,
        BlockError::Unsupported => VdbaError::NotSupported,
        BlockError::DeviceFault => VdbaError::DeviceFault,
        BlockError::DmaError => VdbaError::DmaAllocationFailed,
        BlockError::OutOfBounds => VdbaError::OutOfBounds,
        BlockError::ReadOnly => VdbaError::NotSupported,
        BlockError::PowerLoss => VdbaError::DeviceFault,
        BlockError::NoSpace => VdbaError::DeviceFault,
        BlockError::NoMemory => VdbaError::DmaAllocationFailed,
    }
}

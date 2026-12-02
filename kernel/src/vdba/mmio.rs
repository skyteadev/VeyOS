//! VDBA Memory-Mapped I/O (MMIO) abstraction with strict bounds checking.

use crate::paging::{self, PageTableFlags, PhysAddr, VirtAddr};
use crate::vdba::error::{VdbaError, VdbaResult};

/// Strongly-typed VDBA MMIO region with strict bounds enforcement.
#[derive(Debug)]
pub struct VdbaMmioRegion {
    inner: paging::MmioRegion,
}

impl VdbaMmioRegion {
    /// Map a physical MMIO address range into virtual memory.
    ///
    /// # Safety
    /// Caller must ensure `phys` points to a genuine hardware device MMIO register space.
    pub unsafe fn map(phys: PhysAddr, size: usize) -> VdbaResult<Self> {
        let flags = PageTableFlags::PRESENT
            | PageTableFlags::WRITABLE
            | PageTableFlags::CACHE_DISABLE
            | PageTableFlags::WRITE_THROUGH;

        let region = paging::map_mmio(phys, size, flags).map_err(|_| VdbaError::IoError)?;
        Ok(Self { inner: region })
    }

    /// Wrap an existing kernel MmioRegion.
    pub const fn from_raw_region(region: paging::MmioRegion) -> Self {
        Self { inner: region }
    }

    #[inline]
    pub fn phys_base(&self) -> PhysAddr {
        self.inner.phys_addr()
    }

    #[inline]
    pub fn virt_base(&self) -> VirtAddr {
        self.inner.virt_addr()
    }

    #[inline]
    pub fn size(&self) -> usize {
        self.inner.size()
    }

    /// Checked read of an 8-bit unsigned value from the specified byte offset.
    #[inline]
    pub fn try_read8(&self, offset: usize) -> VdbaResult<u8> {
        if offset >= self.inner.size() {
            return Err(VdbaError::OutOfBounds);
        }
        Ok(self.inner.read8(offset))
    }

    /// Checked read of a 16-bit unsigned value from the specified byte offset.
    #[inline]
    pub fn try_read16(&self, offset: usize) -> VdbaResult<u16> {
        if offset
            .checked_add(2)
            .is_none_or(|end| end > self.inner.size())
        {
            return Err(VdbaError::OutOfBounds);
        }
        Ok(self.inner.read16(offset))
    }

    /// Checked read of a 32-bit unsigned value from the specified byte offset.
    #[inline]
    pub fn try_read32(&self, offset: usize) -> VdbaResult<u32> {
        if offset
            .checked_add(4)
            .is_none_or(|end| end > self.inner.size())
        {
            return Err(VdbaError::OutOfBounds);
        }
        Ok(self.inner.read32(offset))
    }

    /// Checked read of a 64-bit unsigned value from the specified byte offset.
    #[inline]
    pub fn try_read64(&self, offset: usize) -> VdbaResult<u64> {
        if offset
            .checked_add(8)
            .is_none_or(|end| end > self.inner.size())
        {
            return Err(VdbaError::OutOfBounds);
        }
        Ok(self.inner.read64(offset))
    }

    /// Checked write of an 8-bit unsigned value to the specified byte offset.
    #[inline]
    pub fn try_write8(&self, offset: usize, val: u8) -> VdbaResult<()> {
        if offset >= self.inner.size() {
            return Err(VdbaError::OutOfBounds);
        }
        self.inner.write8(offset, val);
        Ok(())
    }

    /// Checked write of a 16-bit unsigned value to the specified byte offset.
    #[inline]
    pub fn try_write16(&self, offset: usize, val: u16) -> VdbaResult<()> {
        if offset
            .checked_add(2)
            .is_none_or(|end| end > self.inner.size())
        {
            return Err(VdbaError::OutOfBounds);
        }
        self.inner.write16(offset, val);
        Ok(())
    }

    /// Checked write of a 32-bit unsigned value to the specified byte offset.
    #[inline]
    pub fn try_write32(&self, offset: usize, val: u32) -> VdbaResult<()> {
        if offset
            .checked_add(4)
            .is_none_or(|end| end > self.inner.size())
        {
            return Err(VdbaError::OutOfBounds);
        }
        self.inner.write32(offset, val);
        Ok(())
    }

    /// Checked write of a 64-bit unsigned value to the specified byte offset.
    #[inline]
    pub fn try_write64(&self, offset: usize, val: u64) -> VdbaResult<()> {
        if offset
            .checked_add(8)
            .is_none_or(|end| end > self.inner.size())
        {
            return Err(VdbaError::OutOfBounds);
        }
        self.inner.write64(offset, val);
        Ok(())
    }

    #[inline]
    pub fn read8(&self, offset: usize) -> u8 {
        self.inner.read8(offset)
    }

    #[inline]
    pub fn read16(&self, offset: usize) -> u16 {
        self.inner.read16(offset)
    }

    #[inline]
    pub fn read32(&self, offset: usize) -> u32 {
        self.inner.read32(offset)
    }

    #[inline]
    pub fn read64(&self, offset: usize) -> u64 {
        self.inner.read64(offset)
    }

    #[inline]
    pub fn write8(&self, offset: usize, val: u8) {
        self.inner.write8(offset, val);
    }

    #[inline]
    pub fn write16(&self, offset: usize, val: u16) {
        self.inner.write16(offset, val);
    }

    #[inline]
    pub fn write32(&self, offset: usize, val: u32) {
        self.inner.write32(offset, val);
    }

    #[inline]
    pub fn write64(&self, offset: usize, val: u64) {
        self.inner.write64(offset, val);
    }
}

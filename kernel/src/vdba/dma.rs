//! VDBA Direct Memory Access (DMA) buffer management with physical/virtual distinction.

use crate::paging::PhysAddr;
use crate::pmm;
use crate::vdba::error::{VdbaError, VdbaResult};

/// Represents a contiguous physical DMA buffer with distinct virtual and physical accessors.
#[derive(Debug)]
pub struct DmaBuffer {
    phys_addr: PhysAddr,
    virt_ptr: *mut u8,
    size: usize,
    page_count: usize,
}

// Safety: DmaBuffer owns a uniquely allocated physical memory region from PMM.
unsafe impl Send for DmaBuffer {}
unsafe impl Sync for DmaBuffer {}

impl DmaBuffer {
    /// Allocate a contiguous, page-aligned DMA buffer from PMM.
    ///
    /// # Safety Invariants
    /// - Guarantees `phys_addr` is a valid, real physical frame allocated from PMM.
    /// - The allocated memory is within the kernel's identity-mapped lower memory (0..1 GiB).
    /// - Caller is responsible for hardware cache coherence and synchronization (e.g. `core::sync::atomic::compiler_fence`).
    pub fn alloc(size: usize) -> VdbaResult<Self> {
        if size == 0 {
            return Err(VdbaError::InvalidParameter);
        }

        let page_count = size.div_ceil(pmm::PAGE_SIZE);
        let phys_frame = if page_count == 1 {
            pmm::alloc_page().ok_or(VdbaError::DmaAllocationFailed)?
        } else {
            pmm::alloc_pages(page_count).ok_or(VdbaError::DmaAllocationFailed)?
        };

        let virt_ptr = phys_frame.as_usize() as *mut u8;

        Ok(Self {
            phys_addr: phys_frame,
            virt_ptr,
            size: page_count * pmm::PAGE_SIZE,
            page_count,
        })
    }

    /// Allocate a contiguous DMA buffer and zero all its contents.
    pub fn alloc_zeroed(size: usize) -> VdbaResult<Self> {
        let mut buf = Self::alloc(size)?;
        buf.zero();
        Ok(buf)
    }

    /// Return the hardware physical address for programming DMA controllers (e.g. PRDT, TRB).
    #[inline]
    pub fn phys_addr(&self) -> PhysAddr {
        self.phys_addr
    }

    /// Return the CPU virtual pointer for software read/write access.
    #[inline]
    pub fn virt_ptr(&self) -> *mut u8 {
        self.virt_ptr
    }

    /// Return the allocated size of the DMA buffer in bytes (multiple of 4096).
    #[inline]
    pub fn size(&self) -> usize {
        self.size
    }

    /// Return the number of 4096-byte pages allocated.
    #[inline]
    pub fn page_count(&self) -> usize {
        self.page_count
    }

    /// Zero the entire DMA buffer memory.
    pub fn zero(&mut self) {
        unsafe {
            core::ptr::write_bytes(self.virt_ptr, 0, self.size);
        }
    }

    /// Return a safe byte slice view into the DMA buffer.
    pub fn as_slice(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.virt_ptr, self.size) }
    }

    /// Return a safe mutable byte slice view into the DMA buffer.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.virt_ptr, self.size) }
    }

    /// Deallocate the DMA buffer and return pages to PMM.
    pub fn dealloc(self) {
        // Handled automatically via Drop implementation
    }
}

impl Drop for DmaBuffer {
    fn drop(&mut self) {
        if self.page_count == 1 {
            let _ = pmm::free_page(self.phys_addr);
        } else if self.page_count > 1 {
            let _ = pmm::free_pages(self.phys_addr, self.page_count);
        }
    }
}

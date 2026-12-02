//! VCL Dedicated Process Virtual Address Space (CR3 / 4-Level Page Table Isolation).

use crate::paging::{
    active_pml4_phys, flush_tlb, write_cr3, MapError, PageTable, PageTableFlags, PhysAddr,
    VirtAddr, ENTRY_COUNT, PAGE_SIZE,
};
use crate::pmm;
use crate::vcl::error::{VclError, VclResult};
use crate::vcl::memory::{MmapFlags, MmapProt, USER_ADDR_END, USER_ADDR_START};

pub const MAX_VMAS: usize = 32;

/// Virtual Memory Area (VMA) tracking region for a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmaRegion {
    pub start: usize,
    pub size: usize,
    pub prot: MmapProt,
    pub flags: MmapFlags,
    pub used: bool,
}

/// Process Address Space managing a dedicated PML4 page table root.
pub struct ProcessAddressSpace {
    pml4_phys: PhysAddr,
    pml4_ptr: *mut PageTable,
    vmas: [VmaRegion; MAX_VMAS],
    mmap_next: usize,
    heap_start: usize,
    heap_current: usize,
}

impl ProcessAddressSpace {
    /// Create a new isolated ProcessAddressSpace, cloning the kernel half of PML4.
    pub fn new() -> VclResult<Self> {
        let pml4_frame = pmm::alloc_page().ok_or(VclError::OutOfMemory)?;
        let pml4_ptr = pml4_frame.as_usize() as *mut PageTable;

        unsafe {
            // Zero out new PML4
            (*pml4_ptr).zero();

            // Clone upper-half and MMIO kernel mappings (entries 1..512)
            let kernel_pml4 = active_pml4_phys().as_usize() as *const PageTable;
            for i in 1..ENTRY_COUNT {
                let entry = (*kernel_pml4).entries[i];
                if entry.is_present() {
                    (*pml4_ptr).entries[i] = entry;
                }
            }

            // Allocate private PDPT (P3) for PML4 entry 0
            let user_pdpt_frame = pmm::alloc_page().ok_or(VclError::OutOfMemory)?;
            let user_pdpt = user_pdpt_frame.as_usize() as *mut PageTable;
            (*user_pdpt).zero();

            // Allocate private PD (P2) for slot 0 (0..1 GiB)
            let user_pd0_frame = pmm::alloc_page().ok_or(VclError::OutOfMemory)?;
            let user_pd0 = user_pd0_frame.as_usize() as *mut PageTable;
            (*user_pd0).zero();

            // Clone kernel identity map (0..1 GiB) with Supervisor permissions (USER bit cleared)
            let kernel_pdpt = (*kernel_pml4).entries[0].addr().as_usize() as *const PageTable;
            if (*kernel_pml4).entries[0].is_present() {
                let kernel_pd0 = (*kernel_pdpt).entries[0].addr().as_usize() as *const PageTable;
                if (*kernel_pdpt).entries[0].is_present() {
                    for i in 0..ENTRY_COUNT {
                        let entry = (*kernel_pd0).entries[i];
                        if entry.is_present() {
                            (*user_pd0).entries[i] = crate::paging::PageTableEntry(
                                entry.0 & !PageTableFlags::USER.bits(),
                            );
                        }
                    }
                }

                // Copy GOP framebuffer entries if present in PDPT above 1GB
                for i in 1..ENTRY_COUNT {
                    let entry = (*kernel_pdpt).entries[i];
                    if entry.is_present() {
                        (*user_pdpt).entries[i] = entry;
                    }
                }
            }

            // Wire up user PD0 and PDPT
            (*user_pdpt).entries[0].set(
                user_pd0_frame,
                PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER,
            );
            (*pml4_ptr).entries[0].set(
                user_pdpt_frame,
                PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER,
            );
        }

        let mut vmas = [VmaRegion {
            start: 0,
            size: 0,
            prot: MmapProt::NONE,
            flags: MmapFlags(0),
            used: false,
        }; MAX_VMAS];

        // Track default initial regions
        vmas[0] = VmaRegion {
            start: 0x0000_0000_1000_0000,
            size: 0,
            prot: MmapProt(MmapProt::READ.0 | MmapProt::WRITE.0),
            flags: MmapFlags(MmapFlags::PRIVATE.0 | MmapFlags::ANONYMOUS.0),
            used: true,
        };

        Ok(Self {
            pml4_phys: pml4_frame,
            pml4_ptr,
            vmas,
            mmap_next: 0x0000_7000_0000_0000,
            heap_start: 0x0000_0000_1000_0000,
            heap_current: 0x0000_0000_1000_0000,
        })
    }

    /// Return the physical address of the PML4 root for CR3.
    #[inline]
    pub fn cr3(&self) -> PhysAddr {
        self.pml4_phys
    }

    /// Activate this address space by loading CR3.
    pub fn activate(&self) {
        unsafe {
            write_cr3(self.pml4_phys);
        }
    }

    /// Map a single 4 KiB page into the user address space.
    pub fn map_user_page(
        &mut self,
        virt: VirtAddr,
        phys: PhysAddr,
        flags: PageTableFlags,
    ) -> Result<(), MapError> {
        let v_addr = virt.as_usize();
        if !(USER_ADDR_START..=USER_ADDR_END).contains(&v_addr) {
            return Err(MapError::NonCanonicalAddress);
        }
        if !virt.is_aligned(PAGE_SIZE as u64) || !phys.is_aligned(PAGE_SIZE as u64) {
            return Err(MapError::AddressNotAligned);
        }

        let pml4 = unsafe { &mut *self.pml4_ptr };

        let p3 = Self::get_or_create_table(&mut pml4.entries[virt.p4_index()])?;
        let p2 = Self::get_or_create_table(&mut p3.entries[virt.p3_index()])?;
        let p1 = Self::get_or_create_table(&mut p2.entries[virt.p2_index()])?;

        let entry = &mut p1.entries[virt.p1_index()];
        if entry.is_present() && entry.flags().contains(PageTableFlags::USER) {
            return Err(MapError::AlreadyMapped);
        }

        // Set User, Present, and requested flags
        entry.set(phys, flags | PageTableFlags::PRESENT | PageTableFlags::USER);
        flush_tlb(virt);
        Ok(())
    }

    /// Unmap a single 4 KiB user page.
    pub fn unmap_user_page(&mut self, virt: VirtAddr) -> Result<PhysAddr, MapError> {
        let v_addr = virt.as_usize();
        if !(USER_ADDR_START..=USER_ADDR_END).contains(&v_addr) {
            return Err(MapError::NonCanonicalAddress);
        }
        if !virt.is_aligned(PAGE_SIZE as u64) {
            return Err(MapError::AddressNotAligned);
        }

        let pml4 = unsafe { &mut *self.pml4_ptr };
        let p4_entry = &mut pml4.entries[virt.p4_index()];
        if !p4_entry.is_present() {
            return Err(MapError::NotMapped);
        }

        let p3 = unsafe { &mut *(p4_entry.addr().as_usize() as *mut PageTable) };
        let p3_entry = &mut p3.entries[virt.p3_index()];
        if !p3_entry.is_present() {
            return Err(MapError::NotMapped);
        }

        let p2 = unsafe { &mut *(p3_entry.addr().as_usize() as *mut PageTable) };
        let p2_entry = &mut p2.entries[virt.p2_index()];
        if !p2_entry.is_present() {
            return Err(MapError::NotMapped);
        }

        let p1 = unsafe { &mut *(p2_entry.addr().as_usize() as *mut PageTable) };
        let p1_entry = &mut p1.entries[virt.p1_index()];
        if !p1_entry.is_present() {
            return Err(MapError::NotMapped);
        }

        let phys = p1_entry.addr();
        p1_entry.set_unused();
        flush_tlb(virt);
        Ok(phys)
    }

    /// Allocate and map an anonymous memory region (mmap).
    pub fn mmap_anonymous(&mut self, addr: usize, len: usize, prot: MmapProt) -> VclResult<usize> {
        if len == 0 {
            return Err(VclError::InvalidArgument);
        }

        let aligned_len = len.div_ceil(PAGE_SIZE) * PAGE_SIZE;
        let start_addr = if addr != 0 {
            if addr < USER_ADDR_START
                || addr
                    .checked_add(aligned_len)
                    .is_none_or(|e| e > USER_ADDR_END)
            {
                return Err(VclError::BadAddress);
            }
            addr
        } else {
            let target = self.mmap_next;
            self.mmap_next += aligned_len;
            target
        };

        // Convert protection flags to PageTableFlags
        let mut page_flags = PageTableFlags::USER | PageTableFlags::PRESENT;
        if prot.0 & MmapProt::WRITE.0 != 0 {
            page_flags = page_flags | PageTableFlags::WRITABLE;
        }
        if prot.0 & MmapProt::EXEC.0 == 0 {
            page_flags = page_flags | PageTableFlags::NO_EXECUTE;
        }

        let pages = aligned_len / PAGE_SIZE;
        for i in 0..pages {
            let frame = pmm::alloc_page().ok_or(VclError::OutOfMemory)?;
            unsafe {
                core::ptr::write_bytes(frame.as_usize() as *mut u8, 0, PAGE_SIZE);
            }
            let virt = VirtAddr::new((start_addr + i * PAGE_SIZE) as u64);
            self.map_user_page(virt, frame, page_flags)
                .map_err(|_| VclError::OutOfMemory)?;
        }

        // Record in VMA table
        for vma in self.vmas.iter_mut() {
            if !vma.used {
                vma.start = start_addr;
                vma.size = aligned_len;
                vma.prot = prot;
                vma.flags = MmapFlags(MmapFlags::PRIVATE.0 | MmapFlags::ANONYMOUS.0);
                vma.used = true;
                break;
            }
        }

        Ok(start_addr)
    }

    /// Unmap a virtual memory region and free underlying physical frames.
    pub fn munmap(&mut self, addr: usize, len: usize) -> VclResult<()> {
        if len == 0 || addr == 0 || !addr.is_multiple_of(PAGE_SIZE) {
            return Err(VclError::InvalidArgument);
        }

        let aligned_len = len.div_ceil(PAGE_SIZE) * PAGE_SIZE;
        let pages = aligned_len / PAGE_SIZE;

        for i in 0..pages {
            let virt = VirtAddr::new((addr + i * PAGE_SIZE) as u64);
            if let Ok(phys) = self.unmap_user_page(virt) {
                let _ = pmm::free_page(phys);
            }
        }

        // Clean up matching VMA
        for vma in self.vmas.iter_mut() {
            if vma.used && vma.start == addr {
                vma.used = false;
                break;
            }
        }

        Ok(())
    }

    /// Modify permissions for an existing mapped memory region.
    pub fn mprotect(&mut self, addr: usize, len: usize, prot: MmapProt) -> VclResult<()> {
        if len == 0 || !addr.is_multiple_of(PAGE_SIZE) {
            return Err(VclError::InvalidArgument);
        }
        let aligned_len = len.div_ceil(PAGE_SIZE) * PAGE_SIZE;
        let pages = aligned_len / PAGE_SIZE;

        let mut flags = PageTableFlags::USER | PageTableFlags::PRESENT;
        if prot.0 & MmapProt::WRITE.0 != 0 {
            flags = flags | PageTableFlags::WRITABLE;
        }
        if prot.0 & MmapProt::EXEC.0 == 0 {
            flags = flags | PageTableFlags::NO_EXECUTE;
        }

        for i in 0..pages {
            let virt = VirtAddr::new((addr + i * PAGE_SIZE) as u64);
            self.set_user_page_flags(virt, flags)
                .map_err(|_| VclError::BadAddress)?;
        }

        for vma in self.vmas.iter_mut() {
            if vma.used && vma.start == addr {
                vma.prot = prot;
                break;
            }
        }

        Ok(())
    }

    /// Update flags on an already mapped 4 KiB user page.
    pub fn set_user_page_flags(
        &mut self,
        virt: VirtAddr,
        flags: PageTableFlags,
    ) -> Result<(), MapError> {
        let v_addr = virt.as_usize();
        if !(USER_ADDR_START..=USER_ADDR_END).contains(&v_addr) {
            return Err(MapError::NonCanonicalAddress);
        }
        let pml4 = unsafe { &mut *self.pml4_ptr };
        let p4 = &mut pml4.entries[virt.p4_index()];
        if !p4.is_present() {
            return Err(MapError::NotMapped);
        }

        let p3 = unsafe { &mut *(p4.addr().as_usize() as *mut PageTable) };
        let p3_entry = &mut p3.entries[virt.p3_index()];
        if !p3_entry.is_present() {
            return Err(MapError::NotMapped);
        }

        let p2 = unsafe { &mut *(p3_entry.addr().as_usize() as *mut PageTable) };
        let p2_entry = &mut p2.entries[virt.p2_index()];
        if !p2_entry.is_present() {
            return Err(MapError::NotMapped);
        }

        let p1 = unsafe { &mut *(p2_entry.addr().as_usize() as *mut PageTable) };
        let p1_entry = &mut p1.entries[virt.p1_index()];
        if !p1_entry.is_present() {
            return Err(MapError::NotMapped);
        }

        let phys = p1_entry.addr();
        p1_entry.set(phys, flags | PageTableFlags::PRESENT | PageTableFlags::USER);
        flush_tlb(virt);
        Ok(())
    }

    /// Update process program break (heap brk).
    pub fn brk(&mut self, new_brk: usize) -> VclResult<usize> {
        if new_brk == 0 {
            return Ok(self.heap_current);
        }

        if new_brk < self.heap_start || new_brk > 0x0000_7000_0000_0000 {
            return Ok(self.heap_current);
        }

        let old_aligned = self.heap_current.div_ceil(PAGE_SIZE) * PAGE_SIZE;
        let new_aligned = new_brk.div_ceil(PAGE_SIZE) * PAGE_SIZE;

        if new_aligned > old_aligned {
            let pages = (new_aligned - old_aligned) / PAGE_SIZE;
            for i in 0..pages {
                let frame = pmm::alloc_page().ok_or(VclError::OutOfMemory)?;
                unsafe {
                    core::ptr::write_bytes(frame.as_usize() as *mut u8, 0, PAGE_SIZE);
                }
                let virt = VirtAddr::new((old_aligned + i * PAGE_SIZE) as u64);
                self.map_user_page(
                    virt,
                    frame,
                    PageTableFlags::USER | PageTableFlags::WRITABLE | PageTableFlags::PRESENT,
                )
                .map_err(|_| VclError::OutOfMemory)?;
            }
        } else if new_aligned < old_aligned {
            let pages = (old_aligned - new_aligned) / PAGE_SIZE;
            for i in 0..pages {
                let virt = VirtAddr::new((new_aligned + i * PAGE_SIZE) as u64);
                if let Ok(phys) = self.unmap_user_page(virt) {
                    let _ = pmm::free_page(phys);
                }
            }
        }

        self.heap_current = new_brk;
        Ok(new_brk)
    }

    fn get_or_create_table(
        entry: &mut crate::paging::PageTableEntry,
    ) -> Result<&'static mut PageTable, MapError> {
        if entry.is_present() && !entry.is_huge() {
            let table_ptr = entry.addr().as_usize() as *mut PageTable;
            Ok(unsafe { &mut *table_ptr })
        } else if entry.is_present() && entry.is_huge() {
            // Split 2 MiB huge page into 512 x 4 KiB pages preserving existing mappings
            let frame = pmm::alloc_page().ok_or(MapError::FrameAllocationFailed)?;
            let table_ptr = frame.as_usize() as *mut PageTable;
            let huge_phys_base = entry.addr().as_u64();
            let flags = PageTableFlags(entry.flags().bits() & !PageTableFlags::HUGE_PAGE.bits());
            unsafe {
                for i in 0..ENTRY_COUNT {
                    (*table_ptr).entries[i].set(
                        PhysAddr(huge_phys_base + (i as u64 * PAGE_SIZE as u64)),
                        flags,
                    );
                }
            }
            entry.set(
                frame,
                PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER,
            );
            Ok(unsafe { &mut *table_ptr })
        } else {
            let frame = pmm::alloc_page().ok_or(MapError::FrameAllocationFailed)?;
            let table_ptr = frame.as_usize() as *mut PageTable;
            unsafe {
                (*table_ptr).zero();
            }
            entry.set(
                frame,
                PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER,
            );
            Ok(unsafe { &mut *table_ptr })
        }
    }
}

impl Drop for ProcessAddressSpace {
    fn drop(&mut self) {
        unsafe {
            // If current CR3 is pointing to this address space, switch back to kernel root PML4
            if crate::paging::read_cr3() == self.pml4_phys {
                write_cr3(active_pml4_phys());
            }

            // Clean up private user page tables in PML4[0]
            let pml4 = &mut *self.pml4_ptr;
            let p4_entry = &mut pml4.entries[0];
            if p4_entry.is_present() && !p4_entry.is_huge() {
                let pdpt_phys = p4_entry.addr();
                let pdpt = &mut *(pdpt_phys.as_usize() as *mut PageTable);

                let pd0_entry = &mut pdpt.entries[0];
                if pd0_entry.is_present() && !pd0_entry.is_huge() {
                    let pd0_phys = pd0_entry.addr();
                    let pd0 = &mut *(pd0_phys.as_usize() as *mut PageTable);

                    for p2_entry in pd0.entries.iter_mut() {
                        if p2_entry.is_present()
                            && p2_entry.flags().contains(PageTableFlags::USER)
                            && !p2_entry.is_huge()
                        {
                            let pt_phys = p2_entry.addr();
                            let pt = &mut *(pt_phys.as_usize() as *mut PageTable);
                            for p1_entry in pt.entries.iter_mut() {
                                if p1_entry.is_present()
                                    && p1_entry.flags().contains(PageTableFlags::USER)
                                {
                                    let page_phys = p1_entry.addr();
                                    let _ = pmm::free_page(page_phys);
                                    p1_entry.set_unused();
                                }
                            }
                            let _ = pmm::free_page(pt_phys);
                            p2_entry.set_unused();
                        }
                    }
                    let _ = pmm::free_page(pd0_phys);
                    pd0_entry.set_unused();
                }

                let _ = pmm::free_page(pdpt_phys);
                p4_entry.set_unused();
            }

            // High user stack trees are private. Never reclaim cloned kernel trees.
            let kernel = &*(active_pml4_phys().as_usize() as *const PageTable);
            for i in 1..ENTRY_COUNT {
                let entry = pml4.entries[i];
                if entry.is_present()
                    && !entry.is_huge()
                    && (!kernel.entries[i].is_present() || entry.addr() != kernel.entries[i].addr())
                {
                    free_private_tree(entry.addr(), 3);
                }
            }

            // Free the PML4 table itself
            let _ = pmm::free_page(self.pml4_phys);
        }
    }
}

/// Only called for owned high-half trees, never for cloned kernel mappings.
unsafe fn free_private_tree(phys: PhysAddr, level: usize) {
    let table = &*(phys.as_usize() as *const PageTable);
    for entry in table.entries.iter() {
        if !entry.is_present() {
            continue;
        }
        if level == 1 {
            if entry.flags().contains(PageTableFlags::USER) {
                let _ = pmm::free_page(entry.addr());
            }
        } else if !entry.is_huge() {
            free_private_tree(entry.addr(), level - 1);
        }
    }
    let _ = pmm::free_page(phys);
}

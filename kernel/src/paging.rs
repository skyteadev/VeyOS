use crate::boot_info::FramebufferInfo;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const PAGE_SIZE: usize = 4096;
pub const ENTRY_COUNT: usize = 512;
const PHYS_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(transparent)]
pub struct PhysAddr(pub u64);

impl PhysAddr {
    pub const fn new(addr: u64) -> Self {
        PhysAddr(addr)
    }

    pub const fn as_u64(self) -> u64 {
        self.0
    }

    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }

    pub const fn is_null(self) -> bool {
        self.0 == 0
    }

    pub const fn is_aligned(self, align: u64) -> bool {
        (self.0 & (align - 1)) == 0
    }

    pub const fn align_down(self, align: u64) -> Self {
        PhysAddr(self.0 & !(align - 1))
    }

    pub const fn align_up(self, align: u64) -> Self {
        PhysAddr((self.0 + align - 1) & !(align - 1))
    }

    pub const fn page_offset(self) -> u64 {
        self.0 & 0xFFF
    }
}

/// 64-bit Virtual Memory Address with x86_64 canonical address support
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(transparent)]
pub struct VirtAddr(pub u64);

impl VirtAddr {
    pub const fn new(addr: u64) -> Self {
        VirtAddr(addr)
    }

    pub const fn new_checked(addr: u64) -> Result<Self, MapError> {
        let v = VirtAddr(addr);
        if v.is_canonical() {
            Ok(v)
        } else {
            Err(MapError::NonCanonicalAddress)
        }
    }

    pub const fn as_u64(self) -> u64 {
        self.0
    }

    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }

    pub fn as_ptr<T>(self) -> *const T {
        self.0 as *const T
    }

    pub fn as_mut_ptr<T>(self) -> *mut T {
        self.0 as *mut T
    }

    /// Validates if address is in canonical form (bits 47..63 must match bit 47)
    pub const fn is_canonical(self) -> bool {
        let sign_extension = (self.0 >> 47) & 0x1FFFF;
        sign_extension == 0 || sign_extension == 0x1FFFF
    }

    pub const fn is_aligned(self, align: u64) -> bool {
        (self.0 & (align - 1)) == 0
    }

    pub const fn align_down(self, align: u64) -> Self {
        VirtAddr(self.0 & !(align - 1))
    }

    pub const fn align_up(self, align: u64) -> Self {
        VirtAddr((self.0 + align - 1) & !(align - 1))
    }

    pub const fn p4_index(self) -> usize {
        ((self.0 >> 39) & 0x1FF) as usize
    }

    pub const fn p3_index(self) -> usize {
        ((self.0 >> 30) & 0x1FF) as usize
    }

    pub const fn p2_index(self) -> usize {
        ((self.0 >> 21) & 0x1FF) as usize
    }

    pub const fn p1_index(self) -> usize {
        ((self.0 >> 12) & 0x1FF) as usize
    }

    pub const fn page_offset(self) -> u64 {
        self.0 & 0xFFF
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PageTableFlags(pub u64);

impl PageTableFlags {
    pub const PRESENT: Self = PageTableFlags(1 << 0);
    pub const WRITABLE: Self = PageTableFlags(1 << 1);
    pub const USER: Self = PageTableFlags(1 << 2);
    pub const WRITE_THROUGH: Self = PageTableFlags(1 << 3);
    pub const CACHE_DISABLE: Self = PageTableFlags(1 << 4);
    pub const ACCESSED: Self = PageTableFlags(1 << 5);
    pub const DIRTY: Self = PageTableFlags(1 << 6);
    pub const HUGE_PAGE: Self = PageTableFlags(1 << 7);
    pub const GLOBAL: Self = PageTableFlags(1 << 8);
    pub const NO_EXECUTE: Self = PageTableFlags(1 << 63);

    pub const fn empty() -> Self {
        PageTableFlags(0)
    }

    pub const fn bits(self) -> u64 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        PageTableFlags(self.0 | other.0)
    }
}

impl core::ops::BitOr for PageTableFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        PageTableFlags(self.0 | rhs.0)
    }
}

impl core::ops::BitAnd for PageTableFlags {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        PageTableFlags(self.0 & rhs.0)
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(transparent)]
pub struct PageTableEntry(pub u64);

impl PageTableEntry {
    pub const fn new() -> Self {
        PageTableEntry(0)
    }

    pub const fn is_unused(self) -> bool {
        self.0 == 0
    }

    pub const fn is_present(self) -> bool {
        (self.0 & PageTableFlags::PRESENT.bits()) != 0
    }

    pub const fn is_huge(self) -> bool {
        (self.0 & PageTableFlags::HUGE_PAGE.bits()) != 0
    }

    pub const fn flags(self) -> PageTableFlags {
        PageTableFlags(self.0 & !PHYS_ADDR_MASK)
    }

    pub const fn addr(self) -> PhysAddr {
        PhysAddr(self.0 & PHYS_ADDR_MASK)
    }

    pub fn set(&mut self, addr: PhysAddr, flags: PageTableFlags) {
        self.0 = (addr.as_u64() & PHYS_ADDR_MASK) | flags.bits();
    }

    pub fn set_unused(&mut self) {
        self.0 = 0;
    }
}

impl Default for PageTableEntry {
    fn default() -> Self {
        Self::new()
    }
}

#[repr(C, align(4096))]
pub struct PageTable {
    pub entries: [PageTableEntry; ENTRY_COUNT],
}

impl PageTable {
    pub const fn empty() -> Self {
        PageTable {
            entries: [PageTableEntry::new(); ENTRY_COUNT],
        }
    }

    pub fn zero(&mut self) {
        for entry in self.entries.iter_mut() {
            entry.set_unused();
        }
    }
}

// Compile-time structural assertions
const _: () = {
    assert!(core::mem::size_of::<PageTableEntry>() == 8);
    assert!(core::mem::size_of::<PageTable>() == 4096);
    assert!(core::mem::align_of::<PageTable>() == 4096);
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapError {
    FrameAllocationFailed,
    AlreadyMapped,
    NotMapped,
    NonCanonicalAddress,
    AddressNotAligned,
    ParentTableIsHugePage,
}

pub struct OffsetPageTable {
    pml4: *mut PageTable,
}

impl OffsetPageTable {
    /// Create a page table walker over the active PML4
    /// # Safety
    /// `pml4` must be a valid, aligned, identity-mapped pointer to a Level 4 Page Table.
    pub unsafe fn new(pml4: *mut PageTable) -> Self {
        OffsetPageTable { pml4 }
    }

    /// Map a single 4 KiB virtual page to a physical frame
    pub fn map_page(
        &mut self,
        virt: VirtAddr,
        phys: PhysAddr,
        flags: PageTableFlags,
    ) -> Result<(), MapError> {
        // PML4[1] is exclusively owned by process roots, never by the kernel mapper.
        if virt.p4_index() == 1 {
            return Err(MapError::NonCanonicalAddress);
        }
        if !virt.is_canonical() {
            return Err(MapError::NonCanonicalAddress);
        }
        if !virt.is_aligned(PAGE_SIZE as u64) || !phys.is_aligned(PAGE_SIZE as u64) {
            return Err(MapError::AddressNotAligned);
        }

        let pml4 = unsafe { &mut *self.pml4 };
        let p3 = Self::get_or_create_next_table(&mut pml4.entries[virt.p4_index()])?;
        let p2 = Self::get_or_create_next_table(&mut p3.entries[virt.p3_index()])?;
        let p1 = Self::get_or_create_next_table(&mut p2.entries[virt.p2_index()])?;

        let entry = &mut p1.entries[virt.p1_index()];
        if entry.is_present() {
            return Err(MapError::AlreadyMapped);
        }

        entry.set(phys, flags | PageTableFlags::PRESENT);
        flush_tlb(virt);
        Ok(())
    }

    /// Unmap a single 4 KiB virtual page and return the physical frame address
    pub fn unmap_page(&mut self, virt: VirtAddr) -> Result<PhysAddr, MapError> {
        if !virt.is_canonical() {
            return Err(MapError::NonCanonicalAddress);
        }
        if !virt.is_aligned(PAGE_SIZE as u64) {
            return Err(MapError::AddressNotAligned);
        }

        let pml4 = unsafe { &mut *self.pml4 };
        let p4_entry = &pml4.entries[virt.p4_index()];
        if !p4_entry.is_present() {
            return Err(MapError::NotMapped);
        }

        let p3 = unsafe { &mut *(p4_entry.addr().as_usize() as *mut PageTable) };
        let p3_entry = &p3.entries[virt.p3_index()];
        if !p3_entry.is_present() {
            return Err(MapError::NotMapped);
        }
        if p3_entry.is_huge() {
            return Err(MapError::ParentTableIsHugePage);
        }

        let p2 = unsafe { &mut *(p3_entry.addr().as_usize() as *mut PageTable) };
        let p2_entry = &p2.entries[virt.p2_index()];
        if !p2_entry.is_present() {
            return Err(MapError::NotMapped);
        }
        if p2_entry.is_huge() {
            return Err(MapError::ParentTableIsHugePage);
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

    /// Translates a virtual address to its corresponding physical address
    pub fn translate(&self, virt: VirtAddr) -> Option<PhysAddr> {
        if !virt.is_canonical() {
            return None;
        }

        let pml4 = unsafe { &*self.pml4 };
        let p4_entry = &pml4.entries[virt.p4_index()];
        if !p4_entry.is_present() {
            return None;
        }

        let p3 = unsafe { &*(p4_entry.addr().as_usize() as *const PageTable) };
        let p3_entry = &p3.entries[virt.p3_index()];
        if !p3_entry.is_present() {
            return None;
        }
        if p3_entry.is_huge() {
            // 1 GiB Huge Page
            let page_offset = virt.as_u64() & 0x3FFF_FFFF;
            return Some(PhysAddr(p3_entry.addr().as_u64() + page_offset));
        }

        let p2 = unsafe { &*(p3_entry.addr().as_usize() as *const PageTable) };
        let p2_entry = &p2.entries[virt.p2_index()];
        if !p2_entry.is_present() {
            return None;
        }
        if p2_entry.is_huge() {
            // 2 MiB Huge Page
            let page_offset = virt.as_u64() & 0x1F_FFFF;
            return Some(PhysAddr(p2_entry.addr().as_u64() + page_offset));
        }

        let p1 = unsafe { &*(p2_entry.addr().as_usize() as *const PageTable) };
        let p1_entry = &p1.entries[virt.p1_index()];
        if !p1_entry.is_present() {
            return None;
        }

        Some(PhysAddr(p1_entry.addr().as_u64() + virt.page_offset()))
    }

    fn get_or_create_next_table(entry: &mut PageTableEntry) -> Result<&mut PageTable, MapError> {
        if entry.is_present() {
            if entry.is_huge() {
                crate::serial_write(b"[VMM] get_or_create_next_table entry.0=");
                crate::serial_hex64(entry.0);
                crate::serial_write(b"\r\n");
                return Err(MapError::ParentTableIsHugePage);
            }
            let table_ptr = entry.addr().as_usize() as *mut PageTable;
            Ok(unsafe { &mut *table_ptr })
        } else {
            // Allocate a new physical frame from PMM
            let frame = crate::pmm::alloc_page().ok_or(MapError::FrameAllocationFailed)?;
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

static ACTIVE_PML4_PHYS: AtomicU64 = AtomicU64::new(0);
static VMM_INITIALIZED: AtomicBool = AtomicBool::new(false);

/// Returns the physical address of the currently active kernel PML4 root
pub fn active_pml4_phys() -> PhysAddr {
    PhysAddr(ACTIVE_PML4_PHYS.load(Ordering::SeqCst))
}

/// Returns an OffsetPageTable walker over the currently active kernel PML4
pub fn active_table() -> OffsetPageTable {
    let pml4_phys = ACTIVE_PML4_PHYS.load(Ordering::SeqCst);
    unsafe { OffsetPageTable::new(pml4_phys as *mut PageTable) }
}

/// Check if VMM has been initialized
pub fn is_initialized() -> bool {
    VMM_INITIALIZED.load(Ordering::SeqCst)
}

/// Map a 4 KiB virtual page to a physical address in the active page table
pub fn map_page(virt: VirtAddr, phys: PhysAddr, flags: PageTableFlags) -> Result<(), MapError> {
    let mut table = active_table();
    table.map_page(virt, phys, flags)
}

/// Unmap a 4 KiB virtual page from the active page table
pub fn unmap_page(virt: VirtAddr) -> Result<PhysAddr, MapError> {
    let mut table = active_table();
    table.unmap_page(virt)
}

/// Translate a virtual address to physical address in the active page table
pub fn translate(virt: VirtAddr) -> Option<PhysAddr> {
    let table = active_table();
    table.translate(virt)
}

/// Query if a virtual address is currently mapped in the active page table
pub fn is_mapped(virt: VirtAddr) -> bool {
    translate(virt).is_some()
}

/// Map a contiguous virtual memory range to physical memory
pub fn map_range(
    virt_start: VirtAddr,
    phys_start: PhysAddr,
    size: usize,
    flags: PageTableFlags,
) -> Result<(), MapError> {
    if size == 0 {
        return Ok(());
    }
    let mut v = virt_start.align_down(PAGE_SIZE as u64);
    let mut p = phys_start.align_down(PAGE_SIZE as u64);
    let end = virt_start.as_u64() + size as u64;

    while v.as_u64() < end {
        map_page(v, p, flags)?;
        v = VirtAddr(v.as_u64() + PAGE_SIZE as u64);
        p = PhysAddr(p.as_u64() + PAGE_SIZE as u64);
    }
    Ok(())
}

/// Unmap a contiguous virtual memory range
pub fn unmap_range(virt_start: VirtAddr, size: usize) -> Result<(), MapError> {
    if size == 0 {
        return Ok(());
    }
    let mut v = virt_start.align_down(PAGE_SIZE as u64);
    let end = virt_start.as_u64() + size as u64;

    while v.as_u64() < end {
        let _ = unmap_page(v)?;
        v = VirtAddr(v.as_u64() + PAGE_SIZE as u64);
    }
    Ok(())
}

/// Invalidate a single virtual address page in CPU TLB
#[inline]
pub fn flush_tlb(virt: VirtAddr) {
    unsafe {
        core::arch::asm!("invlpg [{}]", in(reg) virt.as_u64(), options(nostack, preserves_flags));
    }
}

/// Flush entire CPU TLB by reloading CR3
#[inline]
pub fn flush_tlb_all() {
    unsafe {
        let cr3: u64;
        core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nostack, preserves_flags));
        core::arch::asm!("mov cr3, {}", in(reg) cr3, options(nostack, preserves_flags));
    }
}

/// Read current physical address in CR3 (Level 4 Page Table Base)
#[inline]
pub fn read_cr3() -> PhysAddr {
    let cr3: u64;
    unsafe {
        core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nostack, preserves_flags));
    }
    PhysAddr(cr3 & PHYS_ADDR_MASK)
}

/// Load a new Level 4 Page Table physical address into CR3.
///
/// # Safety
/// The caller must ensure that `pml4` points to a valid, properly formatted PML4 table
/// that keeps essential kernel mappings accessible to avoid immediate page faults.
#[inline]
pub unsafe fn write_cr3(pml4: PhysAddr) {
    core::arch::asm!("mov cr3, {}", in(reg) pml4.as_u64(), options(nostack, preserves_flags));
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(transparent)]
pub struct MmioAddr(pub u64);

impl MmioAddr {
    pub const fn new(addr: u64) -> Self {
        MmioAddr(addr)
    }

    pub const fn as_u64(self) -> u64 {
        self.0
    }

    pub const fn as_ptr<T>(self) -> *const T {
        self.0 as *const T
    }

    pub const fn as_mut_ptr<T>(self) -> *mut T {
        self.0 as *mut T
    }

    /// Read an 8-bit value from MMIO.
    ///
    /// # Safety
    /// Caller must ensure `offset` is within the mapped MMIO region and valid for hardware reads.
    #[inline]
    pub unsafe fn read8(&self, offset: usize) -> u8 {
        core::ptr::read_volatile((self.0 as usize + offset) as *const u8)
    }

    /// Read a 16-bit value from MMIO.
    ///
    /// # Safety
    /// Caller must ensure `offset` is within the mapped MMIO region, naturally aligned, and valid for hardware reads.
    #[inline]
    pub unsafe fn read16(&self, offset: usize) -> u16 {
        core::ptr::read_volatile((self.0 as usize + offset) as *const u16)
    }

    /// Read a 32-bit value from MMIO.
    ///
    /// # Safety
    /// Caller must ensure `offset` is within the mapped MMIO region, naturally aligned, and valid for hardware reads.
    #[inline]
    pub unsafe fn read32(&self, offset: usize) -> u32 {
        core::ptr::read_volatile((self.0 as usize + offset) as *const u32)
    }

    /// Read a 64-bit value from MMIO.
    ///
    /// # Safety
    /// Caller must ensure `offset` is within the mapped MMIO region, naturally aligned, and valid for hardware reads.
    #[inline]
    pub unsafe fn read64(&self, offset: usize) -> u64 {
        core::ptr::read_volatile((self.0 as usize + offset) as *const u64)
    }

    /// Write an 8-bit value to MMIO.
    ///
    /// # Safety
    /// Caller must ensure `offset` is within the mapped MMIO region and valid for hardware writes.
    #[inline]
    pub unsafe fn write8(&self, offset: usize, val: u8) {
        core::ptr::write_volatile((self.0 as usize + offset) as *mut u8, val)
    }

    /// Write a 16-bit value to MMIO.
    ///
    /// # Safety
    /// Caller must ensure `offset` is within the mapped MMIO region, naturally aligned, and valid for hardware writes.
    #[inline]
    pub unsafe fn write16(&self, offset: usize, val: u16) {
        core::ptr::write_volatile((self.0 as usize + offset) as *mut u16, val)
    }

    /// Write a 32-bit value to MMIO.
    ///
    /// # Safety
    /// Caller must ensure `offset` is within the mapped MMIO region, naturally aligned, and valid for hardware writes.
    #[inline]
    pub unsafe fn write32(&self, offset: usize, val: u32) {
        core::ptr::write_volatile((self.0 as usize + offset) as *mut u32, val)
    }

    /// Write a 64-bit value to MMIO.
    ///
    /// # Safety
    /// Caller must ensure `offset` is within the mapped MMIO region, naturally aligned, and valid for hardware writes.
    #[inline]
    pub unsafe fn write64(&self, offset: usize, val: u64) {
        core::ptr::write_volatile((self.0 as usize + offset) as *mut u64, val)
    }
}

/// Strongly-typed mapped MMIO memory region with bounds checking
#[derive(Debug)]
pub struct MmioRegion {
    phys_base: PhysAddr,
    virt_base: VirtAddr,
    size: usize,
    page_count: usize,
}

impl MmioRegion {
    pub const fn new(
        phys_base: PhysAddr,
        virt_base: VirtAddr,
        size: usize,
        page_count: usize,
    ) -> Self {
        Self {
            phys_base,
            virt_base,
            size,
            page_count,
        }
    }

    pub fn phys_addr(&self) -> PhysAddr {
        self.phys_base
    }

    pub fn virt_addr(&self) -> VirtAddr {
        self.virt_base
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn page_count(&self) -> usize {
        self.page_count
    }

    pub fn mmio_addr(&self) -> MmioAddr {
        MmioAddr(self.virt_base.as_u64())
    }

    #[inline]
    pub fn read8(&self, offset: usize) -> u8 {
        assert!(offset < self.size, "MMIO read8 out of bounds");
        unsafe { core::ptr::read_volatile((self.virt_base.as_usize() + offset) as *const u8) }
    }

    #[inline]
    pub fn read16(&self, offset: usize) -> u16 {
        assert!(
            offset + 2 <= self.size && offset + 2 > offset,
            "MMIO read16 out of bounds"
        );
        unsafe { core::ptr::read_volatile((self.virt_base.as_usize() + offset) as *const u16) }
    }

    #[inline]
    pub fn read32(&self, offset: usize) -> u32 {
        assert!(
            offset + 4 <= self.size && offset + 4 > offset,
            "MMIO read32 out of bounds"
        );
        unsafe { core::ptr::read_volatile((self.virt_base.as_usize() + offset) as *const u32) }
    }

    #[inline]
    pub fn read64(&self, offset: usize) -> u64 {
        assert!(
            offset + 8 <= self.size && offset + 8 > offset,
            "MMIO read64 out of bounds"
        );
        unsafe { core::ptr::read_volatile((self.virt_base.as_usize() + offset) as *const u64) }
    }

    #[inline]
    pub fn write8(&self, offset: usize, val: u8) {
        assert!(offset < self.size, "MMIO write8 out of bounds");
        unsafe { core::ptr::write_volatile((self.virt_base.as_usize() + offset) as *mut u8, val) }
    }

    #[inline]
    pub fn write16(&self, offset: usize, val: u16) {
        assert!(
            offset + 2 <= self.size && offset + 2 > offset,
            "MMIO write16 out of bounds"
        );
        unsafe { core::ptr::write_volatile((self.virt_base.as_usize() + offset) as *mut u16, val) }
    }

    #[inline]
    pub fn write32(&self, offset: usize, val: u32) {
        assert!(
            offset + 4 <= self.size && offset + 4 > offset,
            "MMIO write32 out of bounds"
        );
        unsafe { core::ptr::write_volatile((self.virt_base.as_usize() + offset) as *mut u32, val) }
    }

    #[inline]
    pub fn write64(&self, offset: usize, val: u64) {
        assert!(
            offset + 8 <= self.size && offset + 8 > offset,
            "MMIO write64 out of bounds"
        );
        unsafe { core::ptr::write_volatile((self.virt_base.as_usize() + offset) as *mut u64, val) }
    }
}

static mut NEXT_MMIO_VIRT: u64 = 0x0000_6000_0000_0000;

/// Map an MMIO physical address range into a dedicated virtual MMIO window
pub fn map_mmio(
    phys: PhysAddr,
    size: usize,
    flags: PageTableFlags,
) -> Result<MmioRegion, MapError> {
    if size == 0 {
        return Err(MapError::AddressNotAligned);
    }

    let page_offset = phys.page_offset();
    let aligned_phys = phys.align_down(PAGE_SIZE as u64);
    let aligned_size = (size as u64 + page_offset).div_ceil(PAGE_SIZE as u64) as usize * PAGE_SIZE;
    let page_count = aligned_size / PAGE_SIZE;

    let virt_start = unsafe {
        let v = VirtAddr(NEXT_MMIO_VIRT);
        NEXT_MMIO_VIRT += aligned_size as u64;
        v
    };

    let mmio_flags = flags
        | PageTableFlags::PRESENT
        | PageTableFlags::WRITABLE
        | PageTableFlags::CACHE_DISABLE
        | PageTableFlags::WRITE_THROUGH;

    if let Err(e) = map_range(virt_start, aligned_phys, aligned_size, mmio_flags) {
        crate::serial_write(b"[VMM] map_mmio map_range error: ");
        match e {
            MapError::AddressNotAligned => crate::serial_write(b"AddressNotAligned\r\n"),
            MapError::AlreadyMapped => crate::serial_write(b"AlreadyMapped\r\n"),
            MapError::FrameAllocationFailed => crate::serial_write(b"FrameAllocationFailed\r\n"),
            MapError::NonCanonicalAddress => crate::serial_write(b"NonCanonicalAddress\r\n"),
            MapError::NotMapped => crate::serial_write(b"NotMapped\r\n"),
            MapError::ParentTableIsHugePage => crate::serial_write(b"ParentTableIsHugePage\r\n"),
        }
        return Err(e);
    }

    let virt_addr = VirtAddr(virt_start.as_u64() + page_offset);

    Ok(MmioRegion {
        phys_base: phys,
        virt_base: virt_addr,
        size,
        page_count,
    })
}

pub fn init(_fb_info: &FramebufferInfo) {
    unsafe {
        NEXT_MMIO_VIRT = 0x0000_6000_0000_0000;

        let pml4_frame =
            crate::pmm::alloc_page().expect("VMM: Failed to allocate kernel PML4 frame");
        let pml4_ptr = pml4_frame.as_usize() as *mut PageTable;
        core::ptr::write_bytes(pml4_ptr as *mut u8, 0, PAGE_SIZE);

        let pdpt_frame =
            crate::pmm::alloc_page().expect("VMM: Failed to allocate kernel PDPT frame");
        let pdpt_ptr = pdpt_frame.as_usize() as *mut PageTable;
        core::ptr::write_bytes(pdpt_ptr as *mut u8, 0, PAGE_SIZE);

        (*pml4_ptr).entries[0].set(
            pdpt_frame,
            PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
        );

        // Identity-map first 4 GiB (0..0x1_0000_0000) using 4 x PD tables (512 x 2 MiB Huge Pages each)
        // Covers RAM, kernel heap, GOP framebuffer, PCI MMIO, Local APIC (0xFEE00000), IOAPIC (0xFEC00000), and HPET (0xFED00000).
        for gib in 0u64..4 {
            let pd_frame =
                crate::pmm::alloc_page().expect("VMM: Failed to allocate kernel PD frame");
            let pd_ptr = pd_frame.as_usize() as *mut PageTable;
            core::ptr::write_bytes(pd_ptr as *mut u8, 0, PAGE_SIZE);

            (*pdpt_ptr).entries[gib as usize]
                .set(pd_frame, PageTableFlags::PRESENT | PageTableFlags::WRITABLE);

            let base_2mb = gib * 512;
            for i in 0u64..512 {
                let phys_addr = (base_2mb + i) * 0x20_0000;
                (*pd_ptr).entries[i as usize].set(
                    PhysAddr(phys_addr),
                    PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::HUGE_PAGE,
                );
            }
        }

        ACTIVE_PML4_PHYS.store(pml4_frame.as_u64(), Ordering::SeqCst);
        crate::serial_write(b"[VMM] ACTIVE_PML4_PHYS=");
        crate::serial_hex64(pml4_frame.as_u64());
        crate::serial_write(b"\r\n");
        write_cr3(pml4_frame);
        VMM_INITIALIZED.store(true, Ordering::SeqCst);

        run_vmm_selftests();
    }
}

fn run_vmm_selftests() {
    crate::serial_write(b"[VMM] Running 4-level paging self-tests...\r\n");

    crate::serial_write(b"[VMM] Test 1: kernel code translation\r\n");
    let kernel_code_virt = VirtAddr(0x10000);
    let code_trans = translate(kernel_code_virt);
    if let Some(phys) = code_trans {
        if phys.as_u64() != 0x10000 {
            panic!("VMM Self-Test Failed: kernel code physical translation mismatch");
        }
    } else {
        panic!("VMM Self-Test Failed: kernel code not mapped");
    }

    crate::serial_write(b"[VMM] Test 2: huge page translation\r\n");
    let huge_virt = VirtAddr(0x0020_0000);
    let huge_trans = translate(huge_virt);
    if huge_trans != Some(PhysAddr(0x0020_0000)) {
        panic!("VMM Self-Test Failed: 2 MiB huge page translation mismatch");
    }

    crate::serial_write(b"[VMM] Test 3: map_page\r\n");
    let test_frame = crate::pmm::alloc_page().expect("VMM Self-Test: failed to alloc test frame");
    let test_virt = VirtAddr(0x0000_7000_1000_0000);

    if is_mapped(test_virt) {
        panic!("VMM Self-Test Failed: test_virt was unexpectedly mapped");
    }

    let map_res = map_page(
        test_virt,
        test_frame,
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
    );
    if map_res.is_err() {
        panic!("VMM Self-Test Failed: map_page failed");
    }

    crate::serial_write(b"[VMM] Test 4: verify mapped memory read/write\r\n");
    let trans = translate(test_virt);
    if trans != Some(test_frame) {
        panic!("VMM Self-Test Failed: translation does not match mapped frame");
    }

    unsafe {
        let ptr = test_virt.as_mut_ptr::<u64>();
        *ptr = 0xCAFE_BABE_DEAD_BEEF;
        if *ptr != 0xCAFE_BABE_DEAD_BEEF {
            panic!("VMM Self-Test Failed: readback value mismatch");
        }
    }

    crate::serial_write(b"[VMM] Test 5: duplicate map\r\n");
    let dup_res = map_page(
        test_virt,
        test_frame,
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
    );
    if dup_res != Err(MapError::AlreadyMapped) {
        panic!("VMM Self-Test Failed: duplicate mapping was not rejected");
    }

    crate::serial_write(b"[VMM] Test 6: unmap_page\r\n");
    let unmap_res = unmap_page(test_virt);
    if unmap_res != Ok(test_frame) {
        panic!("VMM Self-Test Failed: unmap_page failed or returned wrong frame");
    }

    if is_mapped(test_virt) {
        panic!("VMM Self-Test Failed: test_virt still mapped after unmap");
    }

    let _ = crate::pmm::free_page(test_frame);

    crate::serial_write(b"[VMM] Test 7: error cases\r\n");
    let unaligned_virt = VirtAddr(0x0000_7000_1000_0123);
    let unaligned_res = map_page(
        unaligned_virt,
        PhysAddr(0x100000),
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
    );
    if unaligned_res != Err(MapError::AddressNotAligned) {
        panic!("VMM Self-Test Failed: unaligned virtual address was not rejected");
    }

    let non_canonical = VirtAddr(0x000F_FFFF_0000_0000);
    let non_can_res = map_page(
        non_canonical,
        PhysAddr(0x100000),
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
    );
    if non_can_res != Err(MapError::NonCanonicalAddress) {
        panic!("VMM Self-Test Failed: non-canonical address was not rejected");
    }

    crate::serial_write(b"[VMM] Test 8: map_mmio\r\n");
    let mmio_test_phys = PhysAddr(0xFEC0_0000);
    let mmio_region = map_mmio(mmio_test_phys, 0x1000, PageTableFlags::empty())
        .expect("VMM Self-Test: map_mmio failed");
    if mmio_region.phys_addr() != mmio_test_phys || mmio_region.size() != 0x1000 {
        panic!("VMM Self-Test Failed: MMIO region metadata mismatch");
    }
    if !mmio_region.virt_addr().is_canonical() {
        panic!("VMM Self-Test Failed: MMIO virtual address is non-canonical");
    }
    if !is_mapped(mmio_region.virt_addr()) {
        panic!("VMM Self-Test Failed: MMIO region is not mapped in page table");
    }

    crate::serial_write(b"[VMM] Self-tests passed successfully (8/8)!\r\n");
}

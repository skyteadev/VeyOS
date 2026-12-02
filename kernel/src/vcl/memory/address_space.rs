//! One private user PML4 slot; all other trees are borrowed supervisor mappings.
use super::{MmapFlags, MmapProt, USER_ADDR_END, USER_ADDR_START};
use crate::paging::{
    self, PageTable, PageTableEntry, PageTableFlags as F, PhysAddr, VirtAddr, PAGE_SIZE,
};
use crate::pmm;
use crate::vcl::error::{VclError as E, VclResult};
use alloc::vec::Vec;
pub const MAX_VMAS: usize = 32;
const MAX_USER_PAGES: usize = 256;
const MAX_USER_TABLES: usize = 1 + 2 * MAX_USER_PAGES;
#[derive(Debug, Clone, Copy)]
pub struct VmaRegion {
    pub start: usize,
    pub size: usize,
    pub prot: MmapProt,
    pub flags: MmapFlags,
    pub used: bool,
}
const EMPTY_VMA: VmaRegion = VmaRegion {
    start: 0,
    size: 0,
    prot: MmapProt::NONE,
    flags: MmapFlags(0),
    used: false,
};
struct OwnedPage {
    va: usize,
    frame: PhysAddr,
    prot: MmapProt,
}
pub struct ProcessAddressSpace {
    pml4_phys: PhysAddr,
    // Authority comes from these allocation records, never merely from a USER bit.
    tables: Vec<PhysAddr>,
    pages: Vec<OwnedPage>,
    vmas: [VmaRegion; MAX_VMAS],
    mmap_next: usize,
    heap_start: usize,
    heap_current: usize,
}
pub fn user_range(addr: usize, size: usize) -> VclResult<()> {
    let end = addr.checked_add(size).ok_or(E::BadAddress)?;
    if addr < USER_ADDR_START || addr >= USER_ADDR_END || end > USER_ADDR_END {
        return Err(E::BadAddress);
    }
    Ok(())
}
fn rounded(len: usize) -> VclResult<usize> {
    if len == 0 {
        return Err(E::InvalidArgument);
    }
    len.checked_add(PAGE_SIZE - 1)
        .map(|n| n & !(PAGE_SIZE - 1))
        .ok_or(E::BadAddress)
}
fn flags(prot: MmapProt) -> VclResult<F> {
    // x86 cannot represent execute-only/write-only. Enforce W^X as well.
    if prot.0 & !7 != 0 || (prot.0 != 0 && prot.0 & 1 == 0) || prot.0 & 6 == 6 {
        return Err(E::InvalidArgument);
    }
    let mut f = F::USER;
    if prot.0 != 0 {
        f = f | F::PRESENT;
    }
    if prot.0 & 2 != 0 {
        f = f | F::WRITABLE;
    }
    if prot.0 & 4 == 0 {
        f = f | F::NO_EXECUTE;
    }
    Ok(f)
}
impl ProcessAddressSpace {
    pub fn new() -> VclResult<Self> {
        let root = pmm::alloc_page().ok_or(E::OutOfMemory)?;
        unsafe {
            let dst = &mut *(root.as_usize() as *mut PageTable);
            dst.zero();
            let src = &*(paging::active_pml4_phys().as_usize() as *const PageTable);
            if src.entries[1].is_present() {
                let _ = pmm::free_page(root);
                return Err(E::BadAddress);
            }
            for i in 0..512 {
                if i != 1 && src.entries[i].is_present() {
                    dst.entries[i] = PageTableEntry(src.entries[i].0 & !F::USER.bits());
                }
            }
        }
        let heap = USER_ADDR_START + 0x2000_0000;
        Ok(Self {
            pml4_phys: root,
            tables: Vec::new(),
            pages: Vec::new(),
            vmas: [EMPTY_VMA; MAX_VMAS],
            mmap_next: USER_ADDR_START + 0x1_0000_0000,
            heap_start: heap,
            heap_current: heap,
        })
    }
    pub fn cr3(&self) -> PhysAddr {
        self.pml4_phys
    }
    pub fn activate(&self) {
        unsafe {
            paging::write_cr3(self.pml4_phys);
        }
    }
    fn invalidate(&self, va: usize) {
        if paging::read_cr3() == self.pml4_phys {
            paging::flush_tlb(VirtAddr(va as u64));
        }
        // Inactive roots have no PCID/global user entries; the next CR3 load flushes.
    }
    fn leaf(&self, va: usize, create: bool) -> VclResult<*mut PageTableEntry> {
        // Creation is handled separately to make the ownership mutation explicit.
        assert!(!create);
        user_range(va, 1)?;
        let v = VirtAddr(va as u64);
        let mut table = self.pml4_phys;
        for index in [v.p4_index(), v.p3_index(), v.p2_index()] {
            let e = unsafe { (*(table.as_usize() as *const PageTable)).entries[index] };
            if !e.is_present()
                || !e.flags().contains(F::USER)
                || !e.flags().contains(F::WRITABLE)
                || e.is_huge()
                || !self.tables.contains(&e.addr())
            {
                return Err(E::BadAddress);
            }
            table = e.addr();
        }
        Ok(unsafe { &mut (*(table.as_usize() as *mut PageTable)).entries[v.p1_index()] })
    }
    fn create_leaf(&mut self, va: usize) -> VclResult<*mut PageTableEntry> {
        user_range(va, PAGE_SIZE)?;
        let v = VirtAddr(va as u64);
        let mut table = self.pml4_phys;
        for index in [v.p4_index(), v.p3_index(), v.p2_index()] {
            let e = unsafe { &mut (*(table.as_usize() as *mut PageTable)).entries[index] };
            if e.is_present() {
                if e.is_huge() || !e.flags().contains(F::USER) || !self.tables.contains(&e.addr()) {
                    return Err(E::BadAddress);
                }
            } else {
                if self.tables.len() >= MAX_USER_TABLES {
                    return Err(E::OutOfMemory);
                }
                self.tables.try_reserve(1).map_err(|_| E::OutOfMemory)?;
                let frame = pmm::alloc_page().ok_or(E::OutOfMemory)?;
                unsafe {
                    (*(frame.as_usize() as *mut PageTable)).zero();
                }
                self.tables.push(frame);
                e.set(frame, F::USER | F::PRESENT | F::WRITABLE);
            }
            table = e.addr();
        }
        Ok(unsafe { &mut (*(table.as_usize() as *mut PageTable)).entries[v.p1_index()] })
    }
    /// Allocates a new owned frame. Raw physical-frame insertion is intentionally unavailable.
    pub fn allocate_user_page(&mut self, virt: VirtAddr, f: F) -> VclResult<PhysAddr> {
        if f.bits() & !(F::PRESENT | F::USER | F::WRITABLE | F::NO_EXECUTE).bits() != 0 {
            return Err(E::InvalidArgument);
        }
        let va = virt.as_usize();
        user_range(va, PAGE_SIZE)?;
        if va % PAGE_SIZE != 0 {
            return Err(E::InvalidArgument);
        }
        if self.pages.iter().any(|p| p.va == va) {
            return Err(E::AlreadyExists);
        }
        if self.pages.len() == MAX_USER_PAGES {
            return Err(E::OutOfMemory);
        }
        let prot = MmapProt(
            1 | if f.contains(F::WRITABLE) { 2 } else { 0 }
                | if !f.contains(F::NO_EXECUTE) { 4 } else { 0 },
        );
        let f = flags(prot)?;
        self.pages.try_reserve(1).map_err(|_| E::OutOfMemory)?;
        let leaf = match self.create_leaf(va) {
            Ok(p) => p,
            Err(e) => {
                self.prune(va);
                return Err(e);
            }
        };
        if unsafe { (*leaf).0 != 0 } {
            return Err(E::AlreadyExists);
        }
        let frame = match pmm::alloc_page() {
            Some(p) => p,
            None => {
                self.prune(va);
                return Err(E::OutOfMemory);
            }
        };
        unsafe {
            core::ptr::write_bytes(frame.as_usize() as *mut u8, 0, PAGE_SIZE);
            (*leaf).set(frame, f);
        }
        self.pages.push(OwnedPage { va, frame, prot });
        self.invalidate(va);
        Ok(frame)
    }
    fn owned_leaf(&self, va: usize) -> VclResult<(&OwnedPage, *mut PageTableEntry)> {
        let p = self
            .pages
            .iter()
            .find(|p| p.va == va)
            .ok_or(E::BadAddress)?;
        let e = self.leaf(va, false)?;
        if unsafe { (*e).addr() != p.frame || (*e).is_huge() || !(*e).flags().contains(F::USER) } {
            return Err(E::BadAddress);
        }
        Ok((p, e))
    }
    pub fn validate_access(&self, addr: usize, len: usize, write: bool) -> VclResult<()> {
        user_range(addr, len)?;
        if len == 0 {
            return Ok(());
        }
        let end = addr + len;
        let mut va = addr & !(PAGE_SIZE - 1);
        while va < end {
            let (p, e) = self.owned_leaf(va)?;
            let f = unsafe { (*e).flags() };
            if !f.contains(F::PRESENT)
                || p.prot.0 & 1 == 0
                || (write && (!f.contains(F::WRITABLE) || p.prot.0 & 2 == 0))
            {
                return Err(E::BadAddress);
            }
            va += PAGE_SIZE;
        }
        Ok(())
    }
    /// Caller pins this address space via PROCESS_LOCK across validation and copying.
    pub(crate) unsafe fn copy_bytes(
        &self,
        addr: usize,
        kernel: *mut u8,
        len: usize,
        write: bool,
    ) -> VclResult<()> {
        self.validate_access(addr, len, write)?; // Preflight all pages: no partial invalid writes.
        let mut done = 0;
        while done < len {
            let va = (addr + done) & !(PAGE_SIZE - 1);
            let off = (addr + done) & (PAGE_SIZE - 1);
            let (p, _) = self.owned_leaf(va)?;
            let n = (PAGE_SIZE - off).min(len - done);
            // Physical supervisor alias: never dereference a user virtual pointer at CPL0.
            let phys = (p.frame.as_usize() + off) as *mut u8;
            if write {
                core::ptr::copy_nonoverlapping(kernel.add(done), phys, n);
            } else {
                core::ptr::copy_nonoverlapping(phys, kernel.add(done), n);
            }
            done += n;
        }
        Ok(())
    }
    fn unmap_one(&mut self, va: usize) -> VclResult<()> {
        let (_, e) = self.owned_leaf(va)?;
        let index = self
            .pages
            .iter()
            .position(|p| p.va == va)
            .ok_or(E::BadAddress)?;
        unsafe {
            (*e).set_unused();
        }
        self.invalidate(va);
        let p = self.pages.swap_remove(index);
        pmm::free_page(p.frame).map_err(|_| E::BadAddress)?;
        self.prune(va);
        Ok(())
    }
    fn prune(&mut self, va: usize) {
        let v = VirtAddr(va as u64);
        let mut table = self.pml4_phys;
        let mut path = [(core::ptr::null_mut::<PageTableEntry>(), PhysAddr(0)); 3];
        for (depth, index) in [v.p4_index(), v.p3_index(), v.p2_index()]
            .into_iter()
            .enumerate()
        {
            let parent = unsafe {
                &mut (*(table.as_usize() as *mut PageTable)).entries[index] as *mut PageTableEntry
            };
            let entry = unsafe { *parent };
            if !entry.is_present() || entry.is_huge() || !self.tables.contains(&entry.addr()) {
                break;
            }
            table = entry.addr();
            path[depth] = (parent, table);
        }
        for (parent, frame) in path.into_iter().rev() {
            if parent.is_null() {
                continue;
            }
            let empty = unsafe {
                (*(frame.as_usize() as *const PageTable))
                    .entries
                    .iter()
                    .all(|e| e.0 == 0)
            };
            if !empty {
                break;
            }
            unsafe {
                (*parent).set_unused();
            }
            // Flush walk caches BEFORE freeing/reusing an unlinked table frame.
            if crate::paging::read_cr3() == self.pml4_phys {
                unsafe {
                    crate::paging::write_cr3(self.pml4_phys);
                }
            }
            let i = self.tables.iter().position(|p| *p == frame).unwrap();
            self.tables.swap_remove(i);
            pmm::free_page(frame).expect("private table ownership");
        }
    }
    fn change_one(&mut self, va: usize, prot: MmapProt) -> VclResult<()> {
        let f = flags(prot)?;
        let (p, e) = self.owned_leaf(va)?;
        let frame = p.frame;
        unsafe {
            (*e).set(frame, f);
        }
        self.pages.iter_mut().find(|p| p.va == va).unwrap().prot = prot;
        self.invalidate(va);
        Ok(())
    }
    fn region(&self, addr: usize, len: usize) -> VclResult<usize> {
        let len = rounded(len)?;
        user_range(addr, len)?;
        if addr % PAGE_SIZE != 0 {
            return Err(E::InvalidArgument);
        }
        Ok(len)
    }
    fn update_vmas(
        &self,
        addr: usize,
        end: usize,
        prot: Option<MmapProt>,
    ) -> VclResult<[VmaRegion; MAX_VMAS]> {
        let mut out = [EMPTY_VMA; MAX_VMAS];
        let mut next = 0;
        let mut push = |v: VmaRegion| -> VclResult<()> {
            if v.size == 0 {
                return Ok(());
            }
            if next == MAX_VMAS {
                return Err(E::OutOfMemory);
            }
            out[next] = v;
            next += 1;
            Ok(())
        };
        for v in self.vmas.iter().copied().filter(|v| v.used) {
            let ve = v.start + v.size;
            if end <= v.start || addr >= ve {
                push(v)?;
                continue;
            }
            let lo = addr.max(v.start);
            let hi = end.min(ve);
            push(VmaRegion {
                size: lo - v.start,
                ..v
            })?;
            if let Some(p) = prot {
                push(VmaRegion {
                    start: lo,
                    size: hi - lo,
                    prot: p,
                    ..v
                })?;
            }
            push(VmaRegion {
                start: hi,
                size: ve - hi,
                ..v
            })?;
        }
        Ok(out)
    }
    pub fn mmap_anonymous(&mut self, addr: usize, len: usize, prot: MmapProt) -> VclResult<usize> {
        let f = flags(prot)?;
        let len = rounded(len)?;
        let start = if addr == 0 { self.mmap_next } else { addr };
        self.region(start, len)?;
        if self.pages.len() + len / PAGE_SIZE > MAX_USER_PAGES {
            return Err(E::OutOfMemory);
        }
        let slot = self
            .vmas
            .iter()
            .position(|v| !v.used)
            .ok_or(E::OutOfMemory)?;
        for va in (start..start + len).step_by(PAGE_SIZE) {
            if self.pages.iter().any(|p| p.va == va) {
                return Err(E::AlreadyExists);
            }
        }
        let mut mapped = 0;
        for va in (start..start + len).step_by(PAGE_SIZE) {
            match self.allocate_user_page(
                VirtAddr(va as u64),
                if prot.0 == 0 {
                    F::NO_EXECUTE | F::USER
                } else {
                    f
                },
            ) {
                Ok(_) => {
                    mapped += 1;
                    if prot.0 == 0 {
                        self.change_one(va, prot)?;
                    }
                }
                Err(e) => {
                    for n in 0..mapped {
                        self.unmap_one(start + n * PAGE_SIZE)?;
                    }
                    return Err(e);
                }
            }
        }
        self.vmas[slot] = VmaRegion {
            start,
            size: len,
            prot,
            flags: MmapFlags(0x22),
            used: true,
        };
        if addr == 0 {
            self.mmap_next = start + len;
        }
        Ok(start)
    }
    pub fn munmap(&mut self, addr: usize, len: usize) -> VclResult<()> {
        let len = self.region(addr, len)?;
        for va in (addr..addr + len).step_by(PAGE_SIZE) {
            self.owned_leaf(va)?;
        }
        let vmas = self.update_vmas(addr, addr + len, None)?;
        for va in (addr..addr + len).step_by(PAGE_SIZE) {
            self.unmap_one(va)?;
        }
        self.vmas = vmas;
        Ok(())
    }
    pub fn mprotect(&mut self, addr: usize, len: usize, prot: MmapProt) -> VclResult<()> {
        flags(prot)?;
        let len = self.region(addr, len)?;
        for va in (addr..addr + len).step_by(PAGE_SIZE) {
            self.owned_leaf(va)?;
        }
        let vmas = self.update_vmas(addr, addr + len, Some(prot))?;
        for va in (addr..addr + len).step_by(PAGE_SIZE) {
            self.change_one(va, prot)?;
        }
        self.vmas = vmas;
        Ok(())
    }
    pub fn brk(&mut self, new: usize) -> VclResult<usize> {
        if new == 0 {
            return Ok(self.heap_current);
        }
        if new < self.heap_start || new >= USER_ADDR_START + 0x1_0000_0000 {
            return Err(E::BadAddress);
        }
        let old = (self.heap_current + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
        let end = (new + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
        if end > old {
            self.mmap_anonymous(old, end - old, MmapProt(3))?;
        } else if end < old {
            self.munmap(end, old - end)?;
        }
        self.heap_current = new;
        Ok(new)
    }
}
impl Drop for ProcessAddressSpace {
    fn drop(&mut self) {
        // Lifecycle must switch away before destroying a live process root.
        assert_ne!(
            paging::read_cr3(),
            self.pml4_phys,
            "destroying active address space"
        );
        for p in self.pages.drain(..) {
            pmm::free_page(p.frame).expect("user frame ownership");
        }
        for t in self.tables.drain(..).rev() {
            pmm::free_page(t).expect("user table ownership");
        }
        pmm::free_page(self.pml4_phys).expect("user root ownership");
    }
}

/// Controlled corruption injection verifies PS is rejected before any pointer cast.
pub(crate) fn test_huge_guard(a: &mut ProcessAddressSpace, va: usize) {
    let root = a.pml4_phys.as_usize() as *mut PageTable;
    let old = unsafe { (*root).entries[1] };
    unsafe {
        (*root).entries[1] = PageTableEntry(old.0 | F::HUGE_PAGE.bits());
    }
    assert_eq!(a.validate_access(va, 1, false), Err(E::BadAddress));
    unsafe {
        (*root).entries[1] = old;
    }
    let pdpt = old.addr().as_usize() as *mut PageTable;
    let index = VirtAddr(va as u64).p3_index();
    let old = unsafe { (*pdpt).entries[index] };
    unsafe {
        (*pdpt).entries[index] = PageTableEntry(old.0 | F::HUGE_PAGE.bits());
    }
    assert_eq!(a.validate_access(va, 1, false), Err(E::BadAddress));
    unsafe {
        (*pdpt).entries[index] = old;
    }
    let pd = old.addr().as_usize() as *mut PageTable;
    let index = VirtAddr(va as u64).p2_index();
    let old = unsafe { (*pd).entries[index] };
    unsafe {
        (*pd).entries[index] = PageTableEntry(old.0 | F::HUGE_PAGE.bits());
    }
    assert_eq!(a.validate_access(va, 1, false), Err(E::BadAddress));
    unsafe {
        (*pd).entries[index] = old;
    }
}

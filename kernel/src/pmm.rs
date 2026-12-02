use crate::boot_info::{BootDriverInfo, E820Entry};
use crate::paging::PhysAddr;

pub const PAGE_SIZE: usize = 4096;
pub const MAX_PAGES: usize = 262144; // 1 GiB RAM
const BITMAP_SIZE: usize = MAX_PAGES / 32; // 8192 x u32 (32 KiB)

static mut BITMAP: [u32; BITMAP_SIZE] = [0xFFFFFFFF; BITMAP_SIZE];
static mut FREE_PAGES: usize = 0;
static mut TOTAL_PAGES: usize = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmmError {
    AddressNotAligned,
    OutOfBounds,
    DoubleFree,
}

/// # Safety
/// `memory_map` must point to at least `count` valid `E820Entry` structs.
pub unsafe fn init(
    memory_map: *const E820Entry,
    count: usize,
    boot_driver: &BootDriverInfo,
    kernel_stack_base: u64,
    kernel_stack_top: u64,
) {
    if memory_map.is_null() || count == 0 {
        return;
    }

    unsafe {
        FREE_PAGES = 0;
        TOTAL_PAGES = 0;
        BITMAP.fill(0xFFFFFFFF);
    }

    // Scan E820 map and mark Type 1 (Usable RAM) as free
    for i in 0..count {
        let entry = unsafe { &*memory_map.add(i) };
        let base = entry.base;
        let length = entry.length;
        let etype = entry.entry_type;

        if etype == 1 && length > 0 {
            let start = base.div_ceil(PAGE_SIZE as u64) as usize;
            let end = ((base + length) / PAGE_SIZE as u64) as usize;

            for page in start..end.min(MAX_PAGES) {
                mark_free(page);
                unsafe {
                    FREE_PAGES += 1;
                    TOTAL_PAGES += 1;
                }
            }
        }
    }

    // Reserve lower 2MB (BIOS, IVT, VGA buffer, Kernel binary, Stack, Page tables)
    reserve_range(0x0000_0000, 0x0020_0000);

    // Reserve all linked kernel sections, even if BSS grows past the low 2 MiB.
    extern "C" {
        static __kernel_end: u8;
    }
    reserve_range(
        0x10000,
        core::ptr::addr_of!(__kernel_end) as usize - 0x10000,
    );

    // The loader owns the live bootstrap stack until scheduling switches away.
    // Never infer its location from a firmware-specific fixed address.
    if kernel_stack_top > kernel_stack_base
        && kernel_stack_base % PAGE_SIZE as u64 == 0
        && kernel_stack_top % PAGE_SIZE as u64 == 0
        && kernel_stack_top <= MAX_PAGES as u64 * PAGE_SIZE as u64
    {
        reserve_range(
            kernel_stack_base as usize,
            (kernel_stack_top - kernel_stack_base) as usize,
        );
    } else {
        crate::serial_write(
            b"[PMM] invalid loader bootstrap stack range; retaining conservative reservation\r\n",
        );
        reserve_range(0x01FF_0000, 0x0001_0000);
    }

    // Reserve boot driver module if loaded
    if boot_driver.base > 0 && boot_driver.length > 0 {
        reserve_range(boot_driver.base as usize, boot_driver.length as usize);
    }

    run_pmm_selftests();
}

/// Reserve a physical memory range [start .. start + length)
pub fn reserve_range(start_addr: usize, length: usize) {
    let _guard = PmmGuard::new();
    if length == 0 {
        return;
    }
    let start_page = start_addr / PAGE_SIZE;
    let end_page = (start_addr + length).div_ceil(PAGE_SIZE);

    for page in start_page..end_page.min(MAX_PAGES) {
        if !is_used(page) {
            mark_used(page);
            unsafe {
                FREE_PAGES = FREE_PAGES.saturating_sub(1);
            }
        }
    }
}

/// Allocate a single physical 4 KiB page frame
pub fn alloc_page() -> Option<PhysAddr> {
    if injected_failure() {
        return None;
    }
    let _guard = PmmGuard::new();
    unsafe {
        for (i, entry) in BITMAP.iter_mut().enumerate() {
            if *entry != 0xFFFFFFFF {
                for bit in 0..32u32 {
                    if (*entry & (1 << bit)) == 0 {
                        *entry |= 1 << bit;
                        FREE_PAGES = FREE_PAGES.saturating_sub(1);
                        let phys = (i * 32 + bit as usize) * PAGE_SIZE;
                        return Some(PhysAddr(phys as u64));
                    }
                }
            }
        }
        None
    }
}

/// Free a previously allocated physical 4 KiB page frame
pub fn free_page(phys: PhysAddr) -> Result<(), PmmError> {
    let _guard = PmmGuard::new();
    if !phys.is_aligned(PAGE_SIZE as u64) {
        return Err(PmmError::AddressNotAligned);
    }
    let page = phys.as_usize() / PAGE_SIZE;
    if page >= MAX_PAGES {
        return Err(PmmError::OutOfBounds);
    }
    if !is_used(page) {
        return Err(PmmError::DoubleFree);
    }

    mark_free(page);
    unsafe {
        FREE_PAGES += 1;
    }
    Ok(())
}

/// Allocate `count` contiguous physical 4 KiB page frames
pub fn alloc_pages(count: usize) -> Option<PhysAddr> {
    if injected_failure() {
        return None;
    }
    let _guard = PmmGuard::new();
    if count == 0 {
        return None;
    }
    unsafe {
        let mut run_start = 0;
        let mut run_len = 0;

        for page in 0..MAX_PAGES {
            if !is_used(page) {
                if run_len == 0 {
                    run_start = page;
                }
                run_len += 1;
                if run_len == count {
                    for p in run_start..run_start + count {
                        mark_used(p);
                        FREE_PAGES = FREE_PAGES.saturating_sub(1);
                    }
                    let phys = run_start * PAGE_SIZE;
                    return Some(PhysAddr(phys as u64));
                }
            } else {
                run_len = 0;
            }
        }
        None
    }
}

/// Free `count` contiguous physical page frames
pub fn free_pages(phys: PhysAddr, count: usize) -> Result<(), PmmError> {
    let _guard = PmmGuard::new();
    if count == 0 {
        return Ok(());
    }
    if !phys.is_aligned(PAGE_SIZE as u64) {
        return Err(PmmError::AddressNotAligned);
    }
    let start_page = phys.as_usize() / PAGE_SIZE;
    if start_page + count > MAX_PAGES {
        return Err(PmmError::OutOfBounds);
    }

    for p in start_page..start_page + count {
        if !is_used(p) {
            return Err(PmmError::DoubleFree);
        }
    }

    for p in start_page..start_page + count {
        mark_free(p);
        unsafe {
            FREE_PAGES += 1;
        }
    }
    Ok(())
}

pub fn free_pages_count() -> usize {
    unsafe { FREE_PAGES }
}
pub fn total_pages_count() -> usize {
    unsafe { TOTAL_PAGES }
}
pub fn free_mb() -> usize {
    unsafe { FREE_PAGES * PAGE_SIZE / (1024 * 1024) }
}
pub fn total_mb() -> usize {
    unsafe { TOTAL_PAGES * PAGE_SIZE / (1024 * 1024) }
}

#[inline]
fn mark_used(page: usize) {
    unsafe {
        BITMAP[page / 32] |= 1u32 << (page % 32);
    }
}

#[inline]
fn mark_free(page: usize) {
    unsafe {
        BITMAP[page / 32] &= !(1u32 << (page % 32));
    }
}

#[inline]
pub fn is_used(page: usize) -> bool {
    if page >= MAX_PAGES {
        return true;
    }
    unsafe { (BITMAP[page / 32] & (1u32 << (page % 32))) != 0 }
}

fn run_pmm_selftests() {
    crate::serial_write(b"[PMM] Running physical frame allocator self-tests...\r\n");

    let frame1 = alloc_page().expect("PMM Self-Test: alloc_page failed");
    if !frame1.is_aligned(PAGE_SIZE as u64) {
        panic!("PMM Self-Test Failed: frame1 is not 4KB aligned");
    }
    if frame1.as_u64() < 0x0020_0000 {
        panic!("PMM Self-Test Failed: frame1 allocated inside reserved low 2MB");
    }

    let frames = alloc_pages(4).expect("PMM Self-Test: alloc_pages(4) failed");
    if !frames.is_aligned(PAGE_SIZE as u64) {
        panic!("PMM Self-Test Failed: frames are not 4KB aligned");
    }

    let free_res = free_page(frame1);
    if free_res.is_err() {
        panic!("PMM Self-Test Failed: free_page failed");
    }

    let frame1_reuse = alloc_page().expect("PMM Self-Test: re-alloc failed");
    if frame1_reuse != frame1 {
        panic!("PMM Self-Test Failed: freed page was not reused");
    }

    let _ = free_page(frame1_reuse);
    let _ = free_pages(frames, 4);

    crate::serial_write(b"[PMM] Self-tests passed successfully!\r\n");
}

// Serialize bitmap changes against timer preemption (single CPU today).
static PMM_LOCK: crate::heap::IrqSpinlock = crate::heap::IrqSpinlock::new();
struct PmmGuard(u64);
impl PmmGuard {
    fn new() -> Self {
        Self(PMM_LOCK.lock())
    }
}
impl Drop for PmmGuard {
    fn drop(&mut self) {
        PMM_LOCK.unlock(self.0);
    }
}

// Diagnostic failure injection is scoped to the current BSP thread and reset by RAII.
static FAIL_OWNER: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static FAIL_AFTER: core::sync::atomic::AtomicIsize = core::sync::atomic::AtomicIsize::new(-1);
pub(crate) struct AllocationFailure;
pub(crate) fn fail_after(n: isize) -> AllocationFailure {
    assert!(n >= 0);
    assert_eq!(FAIL_AFTER.load(core::sync::atomic::Ordering::Relaxed), -1);
    FAIL_OWNER.store(
        crate::vcl::thread::get_current_tid().as_u64(),
        core::sync::atomic::Ordering::Relaxed,
    );
    FAIL_AFTER.store(n, core::sync::atomic::Ordering::Relaxed);
    AllocationFailure
}
impl Drop for AllocationFailure {
    fn drop(&mut self) {
        FAIL_AFTER.store(-1, core::sync::atomic::Ordering::Relaxed);
    }
}
fn injected_failure() -> bool {
    use core::sync::atomic::Ordering::Relaxed;
    let n = FAIL_AFTER.load(Relaxed);
    if n < 0 || FAIL_OWNER.load(Relaxed) != crate::vcl::thread::get_current_tid().as_u64() {
        return false;
    }
    if n == 0 {
        return true;
    }
    FAIL_AFTER.store(n - 1, Relaxed);
    false
}

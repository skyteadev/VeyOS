use crate::pmm;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr;
use core::sync::atomic::{AtomicBool, Ordering};

const HEAP_PAGES: usize = 1024; // 4MB heap (1024 * 4096)
const HEAP_SIZE: usize = HEAP_PAGES * 4096;
const MAGIC: u32 = 0xDEADBEEF;
const MIN_BLOCK: usize = core::mem::size_of::<BlockHeader>() + 16;

#[repr(C)]
struct BlockHeader {
    size: usize,
    free: u8,
    _pad: [u8; 3],
    magic: u32,
}

const _: () = {
    assert!(core::mem::size_of::<BlockHeader>() == 16);
};

pub struct IrqSpinlock {
    locked: AtomicBool,
}

impl IrqSpinlock {
    pub const fn new() -> Self {
        Self {
            locked: AtomicBool::new(false),
        }
    }

    /// Acquires spinlock and disables interrupts, returning previous RFLAGS
    #[inline]
    pub fn lock(&self) -> u64 {
        let rflags: u64;
        unsafe {
            core::arch::asm!(
                "pushfq",
                "pop {}",
                "cli",
                out(reg) rflags,
            );
        }

        while self.locked.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        rflags
    }

    /// Releases spinlock and restores previous interrupt state
    #[inline]
    pub fn unlock(&self, rflags: u64) {
        self.locked.store(false, Ordering::Release);
        if (rflags & 0x200) != 0 {
            unsafe {
                core::arch::asm!("sti", options(nostack, preserves_flags));
            }
        }
    }
}

impl Default for IrqSpinlock {
    fn default() -> Self {
        Self::new()
    }
}

static HEAP_LOCK: IrqSpinlock = IrqSpinlock::new();
static mut HEAP_START: usize = 0;
static mut HEAP_INITIALIZED: bool = false;

pub struct KernelAllocator;

/// Initialize heap — called once from main before any alloc
pub fn init() {
    unsafe {
        HEAP_LOCK.locked.store(false, Ordering::Release);
        if let Some(base_phys) = pmm::alloc_pages(HEAP_PAGES) {
            let base = base_phys.as_usize();
            HEAP_START = base;
            // Write initial free block covering entire heap
            let hdr = base as *mut BlockHeader;
            (*hdr).size = HEAP_SIZE;
            (*hdr).free = 1;
            (*hdr).magic = MAGIC;
            (*hdr)._pad = [0u8; 3];
            HEAP_INITIALIZED = true;

            // Run self-tests
            run_heap_selftests();
        } else {
            panic!("heap: cannot reserve contiguous 4 MiB bootstrap heap");
        }
    }
}

pub fn is_initialized() -> bool {
    unsafe { HEAP_INITIALIZED }
}

/// Returns (used_bytes, free_bytes) in kernel heap
pub fn stats() -> (usize, usize) {
    let rflags = HEAP_LOCK.lock();
    let mut used = 0usize;
    let mut free = 0usize;
    unsafe {
        if HEAP_INITIALIZED {
            let heap_end = HEAP_START + HEAP_SIZE;
            let mut cur = HEAP_START;
            while cur + core::mem::size_of::<BlockHeader>() <= heap_end {
                let h = header_at(cur);
                if (*h).magic != MAGIC || (*h).size == 0 {
                    break;
                }
                if (*h).free != 0 {
                    free += (*h).size;
                } else {
                    used += (*h).size;
                }
                cur += (*h).size;
            }
        }
    }
    HEAP_LOCK.unlock(rflags);
    (used, free)
}

#[inline]
unsafe fn header_at(addr: usize) -> *mut BlockHeader {
    addr as *mut BlockHeader
}

unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if injected_failure() {
            return ptr::null_mut();
        }
        if !HEAP_INITIALIZED {
            return ptr::null_mut();
        }

        let rflags = HEAP_LOCK.lock();

        let align = layout.align().max(16);
        let data_size = match layout.size().max(1).checked_add(15) {
            Some(n) => n & !15,
            None => {
                HEAP_LOCK.unlock(rflags);
                return ptr::null_mut();
            }
        };

        let mut cur = HEAP_START;
        let heap_end = HEAP_START + HEAP_SIZE;

        while cur + core::mem::size_of::<BlockHeader>() <= heap_end {
            let hdr = header_at(cur);

            // Sanity check
            if (*hdr).magic != MAGIC {
                HEAP_LOCK.unlock(rflags);
                return ptr::null_mut();
            }

            // Split a prefix so the allocation header remains directly before
            // the aligned payload; every block header stays 16-byte aligned.
            let payload = match (cur + 16).checked_add(align - 1) {
                Some(n) => n & !(align - 1),
                None => {
                    HEAP_LOCK.unlock(rflags);
                    return ptr::null_mut();
                }
            };
            let mut allocated = payload - 16;
            if allocated > cur && allocated - cur < MIN_BLOCK {
                allocated = match payload.checked_add(align) {
                    Some(n) => n - 16,
                    None => {
                        HEAP_LOCK.unlock(rflags);
                        return ptr::null_mut();
                    }
                };
            }
            let prefix = allocated - cur;
            let needed = match prefix
                .checked_add(16)
                .and_then(|n| n.checked_add(data_size))
            {
                Some(n) => n,
                None => {
                    HEAP_LOCK.unlock(rflags);
                    return ptr::null_mut();
                }
            };
            if (*hdr).free == 1 && (*hdr).size >= needed {
                let original_size = (*hdr).size;
                if prefix != 0 {
                    (*hdr).size = prefix;
                    ptr::write(
                        header_at(allocated),
                        BlockHeader {
                            size: original_size - prefix,
                            free: 1,
                            _pad: [0; 3],
                            magic: MAGIC,
                        },
                    );
                }
                let hdr = header_at(allocated);
                let used = 16 + data_size;
                let leftover = (*hdr).size - used;
                if leftover >= MIN_BLOCK {
                    ptr::write(
                        header_at(allocated + used),
                        BlockHeader {
                            size: leftover,
                            free: 1,
                            _pad: [0; 3],
                            magic: MAGIC,
                        },
                    );
                    (*hdr).size = used;
                }
                (*hdr).free = 0;
                HEAP_LOCK.unlock(rflags);
                return (allocated + 16) as *mut u8;
            }

            cur += (*hdr).size;
        }

        HEAP_LOCK.unlock(rflags);
        ptr::null_mut()
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        if !HEAP_INITIALIZED || ptr.is_null() {
            return;
        }

        let rflags = HEAP_LOCK.lock();

        let hdr_addr = (ptr as usize) - core::mem::size_of::<BlockHeader>();
        let hdr = header_at(hdr_addr);

        if (*hdr).magic != MAGIC {
            HEAP_LOCK.unlock(rflags);
            return;
        }
        if (*hdr).free != 0 {
            HEAP_LOCK.unlock(rflags);
            panic!("heap: double free at {:p}", ptr);
        }
        (*hdr).free = 1;

        // Coalesce forward
        let heap_end = HEAP_START + HEAP_SIZE;
        // Sweep all free neighbours, including the predecessor. No allocation
        // or logging occurs while the IRQ-safe allocator lock is held.
        let mut cur = HEAP_START;
        loop {
            let h = header_at(cur);
            if (*h).magic != MAGIC {
                break;
            }
            let next = cur + (*h).size;
            if next + core::mem::size_of::<BlockHeader>() > heap_end {
                break;
            }
            let nh = header_at(next);
            if (*nh).magic != MAGIC {
                break;
            }
            if (*h).free == 0 || (*nh).free == 0 {
                cur = next;
                continue;
            }
            // Merge h and nh
            (*h).size += (*nh).size;
            (*nh).magic = 0; // Invalidate merged header
        }

        HEAP_LOCK.unlock(rflags);
    }
}

#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator;

fn run_heap_selftests() {
    crate::serial_write(b"[HEAP] Running kernel allocator self-tests...\r\n");

    let ptr1 = unsafe { ALLOCATOR.alloc(Layout::from_size_align(64, 16).unwrap()) };
    if ptr1.is_null() {
        panic!("Heap Self-Test Failed: alloc(64, 16) returned null");
    }
    if !(ptr1 as usize).is_multiple_of(16) {
        panic!("Heap Self-Test Failed: returned pointer is not 16-byte aligned");
    }

    let ptr2 = unsafe { ALLOCATOR.alloc(Layout::from_size_align(128, 16).unwrap()) };
    if ptr2.is_null() {
        panic!("Heap Self-Test Failed: alloc(128, 16) returned null");
    }

    unsafe {
        core::ptr::write_bytes(ptr1, 0xAA, 64);
        core::ptr::write_bytes(ptr2, 0xBB, 128);
        if *ptr1 != 0xAA || *ptr2 != 0xBB {
            panic!("Heap Self-Test Failed: memory write check failed");
        }
    }

    unsafe {
        ALLOCATOR.dealloc(ptr1, Layout::from_size_align(64, 16).unwrap());
        ALLOCATOR.dealloc(ptr2, Layout::from_size_align(128, 16).unwrap());
    }

    let ptr3 = unsafe { ALLOCATOR.alloc(Layout::from_size_align(192, 16).unwrap()) };
    if ptr3.is_null() {
        panic!("Heap Self-Test Failed: coalesced re-alloc failed");
    }
    unsafe {
        ALLOCATOR.dealloc(ptr3, Layout::from_size_align(192, 16).unwrap());
    }

    let baseline = stats();
    let mut blocks = [ptr::null_mut(); 6];
    let alignments = [8, 16, 32, 64, 256, 4096];
    for (i, align) in alignments.iter().enumerate() {
        let l = Layout::from_size_align(73 + i, *align).unwrap();
        blocks[i] = unsafe { ALLOCATOR.alloc(l) };
        assert!(!blocks[i].is_null() && blocks[i] as usize % align == 0);
        unsafe {
            ptr::write_bytes(blocks[i], i as u8, l.size());
        }
    }
    for i in [2, 0, 4, 1, 5, 3] {
        let l = Layout::from_size_align(73 + i, alignments[i]).unwrap();
        unsafe {
            assert!(*blocks[i].add(l.size() - 1) == i as u8);
            ALLOCATOR.dealloc(blocks[i], l);
        }
    }
    assert_eq!(stats(), baseline);
    unsafe {
        let l = Layout::from_size_align(HEAP_SIZE - 16, 16).unwrap();
        let p = ALLOCATOR.alloc(l);
        assert!(!p.is_null());
        assert!(ALLOCATOR
            .alloc(Layout::from_size_align(1, 16).unwrap())
            .is_null());
        ALLOCATOR.dealloc(p, l);
        assert!(ALLOCATOR
            .alloc(Layout::from_size_align(HEAP_SIZE, 4096).unwrap())
            .is_null());
    }
    assert_eq!(stats(), baseline);
    unsafe {
        let layout = Layout::from_size_align(48, 4096).unwrap();
        let p = ALLOCATOR.alloc_zeroed(layout);
        assert!(!p.is_null() && p as usize % 4096 == 0);
        for i in 0..48 {
            assert_eq!(*p.add(i), 0);
            *p.add(i) = 0xab;
        }
        let q = ALLOCATOR.realloc(p, layout, 300);
        assert!(!q.is_null() && q as usize % 4096 == 0);
        for i in 0..48 {
            assert_eq!(*q.add(i), 0xab);
        }
        ALLOCATOR.dealloc(q, Layout::from_size_align(300, 4096).unwrap());
        assert!(ALLOCATOR
            .alloc(Layout::from_size_align(1, 1usize << 62).unwrap())
            .is_null());
    }
    assert_eq!(stats(), baseline);
    crate::serial_write(b"[TEST:M14] allocator alignment/fragmentation/exhaustion PASS\r\n");
    crate::serial_write(b"[HEAP] Self-tests passed successfully!\r\n");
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

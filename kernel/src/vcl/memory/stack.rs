//! VCL User and Kernel Stack abstractions with full Linux AUXV generation.

use crate::paging::{PageTableFlags, PhysAddr, VirtAddr, PAGE_SIZE};
use crate::pmm;
use crate::vcl::error::{VclError, VclResult};
use crate::vcl::loader::LoadedElf;
use crate::vcl::memory::address_space::ProcessAddressSpace;

pub const USER_STACK_TOP: usize = 0x0000_00FF_FFFF_0000;
pub const USER_STACK_PAGES: usize = 16; // 64 KiB user stack
pub const KERNEL_STACK_PAGES: usize = 4; // 16 KiB kernel stack

// Linux AUXV types
pub const AT_NULL: u64 = 0;
pub const AT_PHDR: u64 = 3;
pub const AT_PHENT: u64 = 4;
pub const AT_PHNUM: u64 = 5;
pub const AT_PAGESZ: u64 = 6;
pub const AT_BASE: u64 = 7;
pub const AT_FLAGS: u64 = 8;
pub const AT_ENTRY: u64 = 9;
pub const AT_UID: u64 = 11;
pub const AT_EUID: u64 = 12;
pub const AT_GID: u64 = 13;
pub const AT_EGID: u64 = 14;
pub const AT_SECURE: u64 = 23;
pub const AT_RANDOM: u64 = 25;

/// Check if CPU supports hardware RDRAND instruction via CPUID leaf 1.
fn cpu_has_rdrand() -> bool {
    crate::vcl::memory::protection::cpuid(1, 0).2 & (1 << 30) != 0
}

/// Generate 64-bit random number using hardware RDRAND or TSC-entropy fallback.
pub fn get_random_u64() -> u64 {
    if cpu_has_rdrand() {
        let mut val: u64 = 0;
        let mut success: u8 = 0;
        unsafe {
            core::arch::asm!(
                "rdrand {0}",
                "setc {1}",
                out(reg) val,
                out(reg_byte) success,
                options(nostack)
            );
        }
        if success == 1 {
            return val;
        }
    }

    // Fallback: CPU timestamp counter mixed with atomic sequence counter
    static COUNTER: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0x5DEECE66D);
    let count = COUNTER.fetch_add(0xBB40E64DA, core::sync::atomic::Ordering::Relaxed);
    let tsc: u64;
    unsafe {
        core::arch::asm!("rdtsc", out("rax") tsc, out("rdx") _, options(nostack));
    }
    tsc.wrapping_mul(6364136223846793005)
        .wrapping_add(count)
        .wrapping_add(1442695040888963407)
}

/// Dedicated Ring 0 Kernel Stack for a process during syscalls and interrupts.
pub struct KernelStack {
    base_frame: PhysAddr,
    page_count: usize,
    borrowed_top: u64,
}

impl KernelStack {
    /// Allocate a page-aligned kernel stack.
    pub fn new() -> VclResult<Self> {
        let base_frame = pmm::alloc_pages(KERNEL_STACK_PAGES).ok_or(VclError::OutOfMemory)?;
        unsafe {
            core::ptr::write_bytes(
                base_frame.as_usize() as *mut u8,
                0,
                KERNEL_STACK_PAGES * PAGE_SIZE,
            );
            let return_slot = base_frame.as_usize() + KERNEL_STACK_PAGES * PAGE_SIZE - 8;
            *(return_slot as *mut u64) =
                crate::vcl::thread::kernel_thread_return as *const () as u64;
        }
        Ok(Self {
            base_frame,
            page_count: KERNEL_STACK_PAGES,
            borrowed_top: 0,
        })
    }

    /// Describe the already-reserved bootstrap stack without taking ownership
    /// of its physical pages. The caller must prove the range remains reserved.
    pub const unsafe fn borrowed(top: u64) -> Self {
        Self {
            base_frame: PhysAddr(0),
            page_count: 0,
            borrowed_top: top,
        }
    }

    /// Return top of stack pointer (grows downwards).
    pub fn top(&self) -> u64 {
        if self.page_count == 0 {
            self.borrowed_top
        } else {
            self.base_frame.as_u64() + (self.page_count * PAGE_SIZE) as u64
        }
    }

    pub fn owns_frames(&self) -> bool {
        self.page_count != 0
    }
}

impl Drop for KernelStack {
    fn drop(&mut self) {
        if self.page_count != 0 {
            pmm::free_pages(self.base_frame, self.page_count)
                .expect("kernel stack ownership corrupted");
        }
    }
}

/// Dedicated Ring 3 User Stack mapped in user virtual memory space.
pub struct UserStack {
    stack_top: usize,
    top_frame: PhysAddr,
}

impl UserStack {
    /// Allocate and map user stack pages into the target address space.
    pub fn new(aspace: &mut ProcessAddressSpace) -> VclResult<Self> {
        let stack_bottom = USER_STACK_TOP - USER_STACK_PAGES * PAGE_SIZE;
        let mut top_frame = PhysAddr(0);

        for i in 0..USER_STACK_PAGES {
            let virt = VirtAddr::new((stack_bottom + i * PAGE_SIZE) as u64);
            let frame = aspace.allocate_user_page(
                virt,
                PageTableFlags::USER | PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE,
            )?;
            if i == USER_STACK_PAGES - 1 {
                top_frame = frame;
            }
        }

        Ok(Self {
            stack_top: USER_STACK_TOP,
            top_frame,
        })
    }

    /// Prepare initial Linux x86_64 process stack (argc, argv, envp, full auxv).
    pub fn prepare_initial_stack(
        &self,
        loaded_elf: &LoadedElf,
        args: &[&str],
        envs: &[&str],
    ) -> VclResult<u64> {
        if args.len() > 16 || envs.len() > 16 {
            return Err(VclError::InvalidArgument);
        }
        let words = 28 + args.len() + envs.len() + 3;
        let mut needed = 16usize + words * 8 + 31;
        for text in args.iter().chain(envs.iter()) {
            needed = needed
                .checked_add(text.len())
                .and_then(|n| n.checked_add(1))
                .ok_or(VclError::InvalidArgument)?;
        }
        if needed > PAGE_SIZE {
            return Err(VclError::BufferTooSmall);
        }
        let mut cur_sp = self.stack_top;
        let top_page_virt_base = USER_STACK_TOP - PAGE_SIZE;
        let top_frame_base = self.top_frame.as_usize();

        // Helper to translate virtual SP in top stack page to physical memory pointer
        let to_phys = |v_addr: usize| -> *mut u8 {
            let offset = v_addr - top_page_virt_base;
            (top_frame_base + offset) as *mut u8
        };

        // 1. Reserve and populate 16 bytes of random entropy for AT_RANDOM
        cur_sp -= 16;
        let random_vaddr = cur_sp as u64;
        let rand0 = get_random_u64();
        let rand1 = get_random_u64();
        unsafe {
            let rand_ptr = to_phys(cur_sp) as *mut u64;
            *rand_ptr = rand0;
            *rand_ptr.add(1) = rand1;
        }

        // 2. Reserve space for env strings
        let mut env_addrs = [0u64; 16];
        let envc = envs.len().min(16);
        for (i, env) in envs.iter().take(envc).enumerate() {
            let bytes = env.as_bytes();
            cur_sp -= bytes.len() + 1;
            unsafe {
                let dst = to_phys(cur_sp);
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
                core::ptr::write(dst.add(bytes.len()), 0); // null terminator
            }
            env_addrs[i] = cur_sp as u64;
        }

        // 3. Reserve space for arg strings
        let mut arg_addrs = [0u64; 16];
        let argc = args.len().min(16);
        for (i, arg) in args.iter().take(argc).enumerate() {
            let bytes = arg.as_bytes();
            cur_sp -= bytes.len() + 1;
            unsafe {
                let dst = to_phys(cur_sp);
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
                core::ptr::write(dst.add(bytes.len()), 0); // null terminator
            }
            arg_addrs[i] = cur_sp as u64;
        }

        // Total 8-byte slots to push:
        // AUXV: 14 pairs = 28 words
        // envp: envc + 1 (null terminator)
        // argv: argc + 1 (null terminator)
        // argc: 1 word
        let total_words = 28 + (envc + 1) + (argc + 1) + 1;
        // Align cur_sp so that after pushing total_words, cur_sp % 16 == 0
        cur_sp &= !15;
        if !total_words.is_multiple_of(2) {
            cur_sp -= 8;
        }

        // 4. Push Full Linux Auxiliary Vector (AUXV)
        let aux_entries: [(u64, u64); 14] = [
            (AT_NULL, 0),
            (AT_RANDOM, random_vaddr),
            (AT_SECURE, 0),
            (AT_EGID, 0),
            (AT_GID, 0),
            (AT_EUID, 0),
            (AT_UID, 0),
            (AT_ENTRY, loaded_elf.entry_point),
            (AT_FLAGS, 0),
            (AT_BASE, 0), // static ET_EXEC has no interpreter load base
            (AT_PAGESZ, PAGE_SIZE as u64),
            (AT_PHNUM, loaded_elf.phdr_count as u64),
            (AT_PHENT, loaded_elf.phdr_entsize as u64),
            (AT_PHDR, loaded_elf.phdr_addr),
        ];

        unsafe {
            for &(aux_type, aux_val) in &aux_entries {
                cur_sp -= 16;
                let aux_ptr = to_phys(cur_sp) as *mut u64;
                *aux_ptr = aux_type;
                *aux_ptr.add(1) = aux_val;
            }

            // 5. NULL terminator for envp
            cur_sp -= 8;
            *(to_phys(cur_sp) as *mut u64) = 0;

            // Push envp pointers in reverse order
            for i in (0..envc).rev() {
                cur_sp -= 8;
                *(to_phys(cur_sp) as *mut u64) = env_addrs[i];
            }

            // 6. NULL terminator for argv
            cur_sp -= 8;
            *(to_phys(cur_sp) as *mut u64) = 0;

            // Push argv pointers in reverse order
            for i in (0..argc).rev() {
                cur_sp -= 8;
                *(to_phys(cur_sp) as *mut u64) = arg_addrs[i];
            }

            // 7. Push argc
            cur_sp -= 8;
            *(to_phys(cur_sp) as *mut u64) = argc as u64;
        }

        Ok(cur_sp as u64)
    }
}

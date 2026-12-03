//! Isolation tests run in their own kernel child, followed by controlled CPL3 faults.
use super::*;
pub(crate) static LAST_FAULT_ERROR: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);
use crate::paging::PAGE_SIZE;
use crate::vcl::error::VclError as E;
use crate::vcl::{process as p, scheduler as s, thread as t};
extern "C" fn worker() {
    let baseline = crate::pmm::free_pages_count();
    let base = USER_ADDR_START + 0x1ff000;
    p::with_current_process_mut(|proc| {
        let a = proc.address_space.as_mut().unwrap();
        a.mmap_anonymous(base, 2 * PAGE_SIZE, MmapProt(3)).unwrap();
        address_space::test_huge_guard(a, base);
    })
    .unwrap();
    let cross = base + PAGE_SIZE - 8;
    let src = [0x5au8; 16];
    let valid = UserSlice::new(cross, 16).unwrap();
    copy_to_user_slice(valid, &src).unwrap();
    let mut dest = [0u8; 16];
    copy_from_user_slice(valid, &mut dest).unwrap();
    assert_eq!(src, dest);
    for bad in [
        0x10000,
        0x400000,
        0x600000000000,
        0x700000000000,
        0x800000000000,
        USER_ADDR_END,
        USER_ADDR_START + 0x999000,
    ] {
        assert!(UserPtr::<u8>::new(bad).is_err());
        let raw = unsafe { UserPtr::<u64>::from_raw_unchecked(bad) };
        assert_eq!(copy_from_user(raw), Err(E::BadAddress));
        assert_eq!(copy_to_user(raw, &0u64), Err(E::BadAddress));
    }
    assert!(UserSlice::<u64>::new(cross, usize::MAX).is_err());
    p::with_current_process_mut(|proc| {
        let a = proc.address_space.as_mut().unwrap();
        a.mprotect(base + PAGE_SIZE, PAGE_SIZE, MmapProt(1))
            .unwrap();
        assert!(a.mmap_anonymous(base, PAGE_SIZE, MmapProt(3)).is_err());
        for bad in [
            0x10000,
            0x1ff000,
            0x200000,
            0x400000,
            0x600000000000,
            0x700000000000,
            USER_ADDR_END,
        ] {
            assert!(a.mmap_anonymous(bad, PAGE_SIZE, MmapProt(3)).is_err());
            assert!(a.mprotect(bad, PAGE_SIZE, MmapProt(1)).is_err());
            assert!(a.munmap(bad, PAGE_SIZE).is_err());
        }
        assert!(a
            .mmap_anonymous(USER_ADDR_END - PAGE_SIZE, usize::MAX, MmapProt(3))
            .is_err());
    })
    .unwrap();
    assert_eq!(copy_to_user_slice(valid, &[0xabu8; 16]), Err(E::BadAddress));
    copy_from_user_slice(valid, &mut dest).unwrap();
    assert_eq!(dest, src); // no partial write
    p::with_current_process_mut(|proc| {
        proc.address_space
            .as_mut()
            .unwrap()
            .munmap(base + PAGE_SIZE, PAGE_SIZE)
            .unwrap()
    })
    .unwrap();
    assert_eq!(copy_from_user_slice(valid, &mut dest), Err(E::BadAddress));
    // A previously checked pointer must be revalidated after a mapping change.
    let stale = UserPtr::<u8>::new(base).unwrap();
    p::with_current_process_mut(|proc| {
        proc.address_space
            .as_mut()
            .unwrap()
            .munmap(base, PAGE_SIZE)
            .unwrap()
    })
    .unwrap();
    assert_eq!(copy_from_user(stale), Err(E::BadAddress));
    assert_eq!(crate::pmm::free_pages_count(), baseline);
    let before = crate::pmm::free_pages_count();
    for _ in 0..16 {
        let mut a = ProcessAddressSpace::new().unwrap();
        let mut b = ProcessAddressSpace::new().unwrap();
        let va = USER_ADDR_START + 0x900000;
        a.mmap_anonymous(va, PAGE_SIZE, MmapProt(3)).unwrap();
        assert_eq!(b.validate_access(va, 1, false), Err(E::BadAddress));
        b.mmap_anonymous(va, PAGE_SIZE, MmapProt(3)).unwrap();
        let mut one = 1u8;
        let mut two = 2u8;
        unsafe {
            a.copy_bytes(va, &mut one, 1, true).unwrap();
            b.copy_bytes(va, &mut two, 1, true).unwrap();
            a.copy_bytes(va, &mut two, 1, false).unwrap();
        }
        assert_eq!(two, 1);
        assert!(UserPtr::<u8>::new(va).is_err()); // not in CURRENT process
        a.munmap(va, PAGE_SIZE).unwrap();
        unsafe {
            b.copy_bytes(va, &mut two, 1, false).unwrap();
        }
        assert_eq!(two, 2);
        drop(a);
        drop(b);
        assert_eq!(crate::pmm::free_pages_count(), before);
    }
    crate::serial_write(b"[TEST:M13] ownership/copy/permissions/huge/isolation/reclaim PASS\r\n");
}
fn wait(pid: p::ProcessId, expected: i32) {
    let actual = wait_for_exit(pid);
    assert_eq!(actual, expected);
}

fn wait_for_exit(pid: p::ProcessId) -> i32 {
    let start = crate::vdba::timer::tick::tick_count();
    while !p::with_process(pid, |p| p.state == p::ProcessState::Zombie).unwrap() {
        assert!(
            crate::vdba::timer::tick::tick_count() - start < 3000,
            "isolation child timeout"
        );
        s::yield_current();
    }
    let exit_code = p::with_process(pid, |p| p.exit_code).unwrap();
    p::reap_zombies();
    assert_eq!(p::get_current_pid().as_u64(), 1);
    assert!(t::with_thread(s::idle_tid(), |t| t.state != t::ThreadState::Dead).unwrap());
    exit_code
}
pub fn run() {
    p::reap_zombies();
    let before = crate::pmm::free_pages_count();
    let pid = p::create_process("memory-tests", Some(p::get_current_pid())).unwrap();
    let a = ProcessAddressSpace::new().unwrap();
    let cr3 = a.cr3().as_u64();
    p::with_process_mut(pid, |p| p.address_space = Some(a)).unwrap();
    let stack = KernelStack::new().unwrap();
    let ctx = t::CpuContext::for_kernel(worker as *const () as u64, stack.top(), cr3);
    let tid = t::create_thread(pid, ctx, Some(stack), 0).unwrap();
    s::enqueue(tid);
    wait(pid, 0);
    assert_eq!(crate::pmm::free_pages_count(), before);
    let binary = include_bytes!("../../../../userland/isolation_test/isolation-test");
    let pid = crate::vcl::exec::spawn_process("isolation-test", binary, &[], &[]).unwrap();
    wait(pid, 0);
    assert_eq!(crate::pmm::free_pages_count(), before);
    for round in 0..3 {
        for (target, write, vector) in [
            (0x10000u64, false, 14),
            (USER_ADDR_START as u64 + 0x800000, false, 14),
            (USER_ADDR_START as u64 + 0x400078, true, 14),
            (0x800000000000, false, 13),
        ] {
            let mut elf = crate::vcl::exec::create_test_elf_binary();
            let entry = USER_ADDR_START as u64 + 0x400078;
            elf[24..32].copy_from_slice(&entry.to_le_bytes());
            elf[80..88].copy_from_slice(&(entry - 120).to_le_bytes());
            elf[88..96].copy_from_slice(&(entry - 120).to_le_bytes());
            elf[68..72].copy_from_slice(&5u32.to_le_bytes());
            elf[120..122].copy_from_slice(&[0x48, 0xb8]);
            elf[122..130].copy_from_slice(&target.to_le_bytes());
            elf[130..133].copy_from_slice(if write {
                &[0xc6, 0x00, 0x00]
            } else {
                &[0x48, 0x8b, 0x00]
            });
            let pid = crate::vcl::exec::spawn_process("fault-test", &elf, &[], &[]).unwrap();
            let exit_code = wait_for_exit(pid);
            let actual_vector = exit_code - 128;
            if target == 0x800000000000 {
                // A non-canonical data reference is #GP architecturally. Some
                // TCG versions route this malformed user address through #PF;
                // both outcomes must still be contained to this child. Check
                // the vector-specific error code instead of requiring one
                // emulator's exception choice.
                assert!(actual_vector == 13 || actual_vector == 14);
                let error = LAST_FAULT_ERROR.load(core::sync::atomic::Ordering::Relaxed);
                if actual_vector == 13 {
                    assert_eq!(error, 0);
                } else {
                    assert_eq!(error & 31, 4); // non-present user read
                }
            } else {
                assert_eq!(actual_vector, vector);
            }
            let expected = if target == 0x800000000000 && actual_vector == 13 {
                0
            } else if write {
                7
            } else if target == 0x10000 {
                5
            } else {
                4
            };
            assert_eq!(
                LAST_FAULT_ERROR.load(core::sync::atomic::Ordering::Relaxed) & 31,
                expected
            );

            assert_eq!(crate::pmm::free_pages_count(), before);
        }
        crate::serial_write(b"[TEST:M13] repeated user faults recovered round=");
        crate::serial_dec(round + 1);
        crate::serial_write(b"\r\n");
    }
    // Instruction fetch from an NX user stack must also be process-local.
    let mut elf = crate::vcl::exec::create_test_elf_binary();
    let entry = USER_ADDR_START as u64 + 0x400078;
    elf[24..32].copy_from_slice(&entry.to_le_bytes());
    elf[80..88].copy_from_slice(&(entry - 120).to_le_bytes());
    elf[88..96].copy_from_slice(&(entry - 120).to_le_bytes());
    elf[68..72].copy_from_slice(&5u32.to_le_bytes());
    elf[120..122].copy_from_slice(&[0x48, 0xb8]);
    elf[122..130].copy_from_slice(&stack::USER_STACK_TOP.to_le_bytes()); // unmapped top adjusted to mapped NX page
    let nx = stack::USER_STACK_TOP as u64 - 128;
    elf[122..130].copy_from_slice(&nx.to_le_bytes());
    elf[130..132].copy_from_slice(&[0xff, 0xe0]);
    let pid = crate::vcl::exec::spawn_process("nx-fault", &elf, &[], &[]).unwrap();
    wait(pid, 142);
    assert_eq!(
        LAST_FAULT_ERROR.load(core::sync::atomic::Ordering::Relaxed) & 31,
        21
    );
    assert_eq!(crate::pmm::free_pages_count(), before);
    crate::serial_write(b"[TEST:M13] fault-containment/NX/root-idle PASS\r\n");
}

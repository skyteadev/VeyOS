//! Bounded deterministic allocation failure and concurrent CPU-state regressions.
use crate::vcl::{error::VclError as E, process as p, scheduler as s, thread as t};
fn wait_status(pid: p::ProcessId, expected: i32) {
    let start = crate::vdba::timer::tick::tick_count();
    while !p::with_process(pid, |p| p.state == p::ProcessState::Zombie).unwrap() {
        assert!(
            crate::vdba::timer::tick::tick_count() - start < 15000,
            "runtime test timeout"
        );
        s::yield_current();
    }
    assert_eq!(p::with_process(pid, |p| p.exit_code).unwrap(), expected);
}
extern "C" fn small_stack_worker() {
    let before = crate::pmm::free_pages_count();
    assert!(matches!(
        crate::vcl::exec::spawn_from_vfs("/dev/zero", &[], &[]),
        Err(E::ExecutableFormatError)
    ));
    let fail = crate::heap::fail_after(0);
    let result = crate::vcl::exec::spawn_from_vfs("/dev/zero", &[], &[]);
    drop(fail);
    assert!(matches!(result, Err(E::OutOfMemory)));
    assert_eq!(crate::pmm::free_pages_count(), before);
}
fn slots() -> usize {
    let mut n = 0;
    p::for_each_process(|_| n += 1);
    n
}
pub fn run(bootstrap_stack_top: u64) {
    p::reap_zombies();
    let (pid, tid, syscall_stack, user_rsp_ptr) = crate::vcl::cpu_local::current().snapshot();
    assert_eq!((pid, tid), (1, 1));
    assert_eq!(syscall_stack, bootstrap_stack_top);
    assert_ne!(user_rsp_ptr, 0);
    assert_eq!(
        unsafe { crate::gdt::kernel_stack_for_cpu(0) },
        Some(syscall_stack)
    );
    let root_owns_stack = t::with_thread(t::ThreadId::new(1), |task| {
        task.kernel_stack
            .as_ref()
            .is_some_and(|stack| !stack.owns_frames() && stack.top() == bootstrap_stack_top)
    })
    .unwrap();
    assert!(
        root_owns_stack,
        "root must borrow the PMM-reserved bootstrap stack"
    );
    let idle_owns_stack = t::with_thread(s::idle_tid(), |task| {
        task.kernel_stack
            .as_ref()
            .is_some_and(|stack| stack.owns_frames() && stack.top() != 0)
    })
    .unwrap();
    assert!(idle_owns_stack, "idle task must own its kernel stack");
    crate::serial_write(
        b"[TEST:M19.2-A] CPU-local identity/syscall stack/TSS/root stack ownership PASS\r\n",
    );
    let baseline = crate::pmm::free_pages_count();
    let heap = crate::heap::stats();
    let count = slots();
    crate::serial_write(b"[TEST:M14] baseline frames=");
    crate::serial_dec(baseline as u64);
    crate::serial_write(b" heap-used=");
    crate::serial_dec(heap.0 as u64);
    crate::serial_write(b" processes=");
    crate::serial_dec(count as u64);
    crate::serial_write(b"\r\n");
    // A failed map must reclaim newly created empty tables immediately, while
    // the address space itself remains alive (not merely on Drop).
    for budget in 0..9 {
        let mut a = crate::vcl::memory::address_space::ProcessAddressSpace::new().unwrap();
        let free = crate::pmm::free_pages_count();
        let injection = crate::pmm::fail_after(budget);
        let base = crate::vcl::memory::USER_ADDR_START + 0x1ff000;
        let result = a.mmap_anonymous(base, 8192, crate::vcl::memory::MmapProt(3));
        drop(injection);
        match result {
            Ok(_) => a.munmap(base, 8192).unwrap(),
            Err(E::OutOfMemory) => (),
            Err(e) => panic!("map rollback {:?}", e),
        }
        assert_eq!(crate::pmm::free_pages_count(), free);
        drop(a);
        assert_eq!(crate::pmm::free_pages_count(), baseline);
        assert_eq!(crate::heap::stats(), heap);
    }
    // Early VFS errors must drop locks; the next call deliberately reacquires.
    let mut byte = [0u8; 1];
    for _ in 0..3 {
        assert!(crate::vfs::read(u64::MAX, &mut byte).is_err());
        assert!(crate::vfs::write(u64::MAX, &byte).is_err());
        assert!(crate::vfs::seek(u64::MAX, crate::vfs::SeekWhence::Start(0)).is_err());
        assert!(crate::vfs::fstat(u64::MAX).is_err());
        assert!(crate::vfs::truncate(u64::MAX, 0).is_err());
        assert!(crate::vfs::is_initialized());
    }
    crate::serial_write(b"[TEST:M14] partial-map rollback/VFS error locks PASS\r\n");
    let pid = p::create_process("small-stack", Some(p::get_current_pid())).unwrap();
    let stack = crate::vcl::memory::stack::KernelStack::new().unwrap();
    let ctx = t::CpuContext::for_kernel(
        small_stack_worker as *const () as u64,
        stack.top(),
        crate::paging::read_cr3().as_u64(),
    );
    let tid = t::create_thread(pid, ctx, Some(stack), 0).unwrap();
    s::enqueue(tid);
    wait_status(pid, 0);
    p::reap_zombies();
    assert_eq!(crate::pmm::free_pages_count(), baseline);
    assert_eq!(crate::heap::stats(), heap);
    crate::serial_write(b"[TEST:M14] 16KiB VFS loader stack/OOM PASS\r\n");
    let mut failed = 0;
    for budget in 0..40 {
        let injection = crate::pmm::fail_after(budget);
        let result = crate::vcl::exec::spawn_process(
            "oom-test",
            crate::vcl::exec::HELLO_ELF_BYTES,
            &[],
            &[],
        );
        drop(injection);
        match result {
            Err(E::OutOfMemory) => failed += 1,
            Ok(pid) => wait_status(pid, 0),
            Err(e) => panic!("unexpected allocation error {:?}", e),
        }
        p::reap_zombies();
        assert_eq!(crate::pmm::free_pages_count(), baseline);
        assert_eq!(crate::heap::stats(), heap);
        assert_eq!(slots(), count);
    }
    assert!(failed > 20 && failed < 40);
    crate::serial_write(b"[TEST:M14] PMM injected failures=");
    crate::serial_dec(failed);
    crate::serial_write(b"/40\r\n");
    let mut heap_failed = 0;
    for budget in 0..12 {
        let injection = crate::heap::fail_after(budget);
        let result = crate::vcl::exec::spawn_process(
            "heap-oom",
            crate::vcl::exec::HELLO_ELF_BYTES,
            &[],
            &[],
        );
        drop(injection);
        match result {
            Err(E::OutOfMemory) => heap_failed += 1,
            Ok(pid) => wait_status(pid, 0),
            Err(e) => panic!("unexpected heap error {:?}", e),
        }
        p::reap_zombies();
        assert_eq!(crate::pmm::free_pages_count(), baseline);
        assert_eq!(crate::heap::stats(), heap);
        assert_eq!(slots(), count);
    }
    assert!(heap_failed > 0 && heap_failed < 12);
    crate::serial_write(b"[TEST:M14] heap injected failures=");
    crate::serial_dec(heap_failed);
    crate::serial_write(b"/12\r\n");
    // Stack preflight must reject long arguments before touching physical aliases.
    let long = [b'a'; 4096];
    let arg = core::str::from_utf8(&long).unwrap();
    assert!(matches!(
        crate::vcl::exec::spawn_process(
            "oversize-stack",
            crate::vcl::exec::HELLO_ELF_BYTES,
            &[arg],
            &[]
        ),
        Err(E::BufferTooSmall)
    ));
    assert_eq!(crate::pmm::free_pages_count(), baseline);
    // Exhaust PCB slots, then verify prepared resources roll back on create failure.
    let mut ids = [p::ProcessId::new(0); p::MAX_PROCESSES];
    let mut n = 0;
    while let Ok(pid) = p::create_process("slot-test", Some(p::get_current_pid())) {
        ids[n] = pid;
        n += 1;
    }
    assert!(matches!(
        crate::vcl::exec::spawn_process("no-slot", crate::vcl::exec::HELLO_ELF_BYTES, &[], &[]),
        Err(E::OutOfMemory)
    ));
    assert_eq!(crate::pmm::free_pages_count(), baseline);
    for pid in &ids[..n] {
        p::exit_process(*pid, 0).unwrap();
    }
    p::reap_zombies();
    assert_eq!(slots(), count);
    // Exhaust TCB slots: failed binding must not leave even a zombie PCB.
    let mut tids = [t::ThreadId::new(0); t::MAX_THREADS];
    let mut n = 0;
    while let Ok(tid) = t::create_thread(p::get_current_pid(), t::CpuContext::empty(), None, 0) {
        tids[n] = tid;
        n += 1;
    }
    assert!(matches!(
        crate::vcl::exec::spawn_process("no-thread", crate::vcl::exec::HELLO_ELF_BYTES, &[], &[]),
        Err(E::OutOfMemory)
    ));
    assert_eq!(slots(), count);
    for tid in &tids[..n] {
        t::terminate_thread(*tid).unwrap();
    }
    t::reap_dead_threads();
    assert_eq!(crate::pmm::free_pages_count(), baseline);
    assert_eq!(crate::heap::stats(), heap);
    crate::serial_write(b"[TEST:M14] PMM/heap/PCB/TCB OOM rollback PASS\r\n");
    let binary = include_bytes!("../../../userland/isolation_test/isolation-test");
    let switches = s::switch_count();
    let preempts = s::preempt_switch_count();
    let first = crate::vcl::exec::spawn_process("runtime-a", binary, &[], &[]).unwrap();
    let second = crate::vcl::exec::spawn_process("runtime-b", binary, &[], &[]).unwrap();
    wait_status(first, 0);
    wait_status(second, 0);
    p::reap_zombies();
    assert!(s::switch_count() > switches + 16);
    assert!(
        s::preempt_switch_count() > preempts,
        "CPU-state test needs actual preemption"
    );
    crate::serial_write(b"[TEST:M14] timer-frame switches=");
    crate::serial_dec(s::preempt_switch_count() - preempts);
    crate::serial_write(b"\r\n");
    assert_eq!(crate::pmm::free_pages_count(), baseline);
    assert_eq!(crate::heap::stats(), heap);
    assert_eq!(slots(), count);
    assert_eq!(p::get_current_pid().as_u64(), 1);
    assert!(t::with_thread(s::idle_tid(), |t| t.state != t::ThreadState::Dead).unwrap());
    crate::serial_write(b"[TEST:M14] concurrent CPU/TLS/lifecycle baseline PASS\r\n");
    for code in [&[0xc5, 0xf8, 0x77][..], &[0xf3, 0x48, 0x0f, 0xae, 0xc0][..]] {
        let mut elf = crate::vcl::exec::create_test_elf_binary();
        let entry = crate::vcl::memory::USER_ADDR_START as u64 + 0x400078;
        elf[24..32].copy_from_slice(&entry.to_le_bytes());
        elf[80..88].copy_from_slice(&(entry - 120).to_le_bytes());
        elf[88..96].copy_from_slice(&(entry - 120).to_le_bytes());
        elf[68..72].copy_from_slice(&5u32.to_le_bytes());
        elf[120..120 + code.len()].copy_from_slice(code);
        let pid = crate::vcl::exec::spawn_process("unsupported-cpu", &elf, &[], &[]).unwrap();
        wait_status(pid, 134);
        p::reap_zombies();
        assert_eq!(crate::pmm::free_pages_count(), baseline);
    }
    assert_eq!(crate::heap::stats(), heap);
    assert_eq!(slots(), count);
    crate::serial_write(b"[TEST:M14] final frames=");
    crate::serial_dec(crate::pmm::free_pages_count() as u64);
    crate::serial_write(b" heap-used=");
    crate::serial_dec(crate::heap::stats().0 as u64);
    crate::serial_write(b" processes=");
    crate::serial_dec(slots() as u64);
    crate::serial_write(b"\r\n");
    crate::serial_write(b"[TEST:M14] AVX/FSGSBASE restriction fault recovery PASS\r\n");
}

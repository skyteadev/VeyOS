//! M15 lifecycle assertions complement the externally supplied Ring 3 fixture.
use crate::vcl::{process as p, scheduler as s, thread as t};
use core::sync::atomic::{AtomicU64, Ordering};
static ORPHAN: AtomicU64 = AtomicU64::new(0);
extern "C" fn parent() {
    let pid = crate::vcl::exec::spawn_process(
        "wait-child",
        crate::vcl::exec::HELLO_ELF_BYTES,
        &["hello"],
        &["TOKEN=kernel"],
    )
    .unwrap();
    assert_eq!(p::wait_child(pid.0 as i32, None, false).unwrap(), pid.0);
    assert!(matches!(
        p::wait_child(pid.0 as i32, None, true),
        Err(crate::vcl::VclError::NoChild)
    ));
    let child = p::create_process("orphan", Some(p::get_current_pid())).unwrap();
    ORPHAN.store(child.0, Ordering::SeqCst);
    // Leaving a zombie exercises adoption and PID 1 automatic collection.
    p::exit_process(child, 7).unwrap();
}
extern "C" fn exec_oom_worker() {
    let free = crate::pmm::free_pages_count();
    let heap = crate::heap::stats();
    let cr3 = crate::paging::read_cr3();
    let mut failures = 0;
    for budget in 0..40 {
        let injection = crate::pmm::fail_after(budget);
        let prepared = crate::vcl::exec::prepare_replace(
            crate::vfs::bootfs::PATH,
            &["rollback"],
            &["TOKEN=test"],
        );
        drop(injection);
        match prepared {
            Ok(image) => drop(image),
            Err(crate::vcl::VclError::OutOfMemory) => failures += 1,
            Err(e) => panic!("exec rollback {:?}", e),
        }
        assert_eq!(crate::paging::read_cr3(), cr3);
        assert_eq!(crate::pmm::free_pages_count(), free);
        assert_eq!(crate::heap::stats(), heap);
    }
    assert!(failures > 15 && failures < 40);
    let mut failures = 0;
    for budget in 0..12 {
        let injection = crate::heap::fail_after(budget);
        let prepared =
            crate::vcl::exec::prepare_replace(crate::vfs::bootfs::PATH, &["rollback"], &[]);
        drop(injection);
        match prepared {
            Ok(image) => drop(image),
            Err(crate::vcl::VclError::OutOfMemory) => failures += 1,
            Err(e) => panic!("exec heap rollback {:?}", e),
        }
        assert_eq!(crate::paging::read_cr3(), cr3);
        assert_eq!(crate::pmm::free_pages_count(), free);
        assert_eq!(crate::heap::stats(), heap);
    }
    assert!(failures > 0 && failures < 12);
    // A non-root parent must not leak a waitable PCB or inherited file reference
    // when the prepared child cannot obtain a TCB.
    let desc = crate::vcl::fs::vcl_open(crate::vfs::bootfs::PATH, 0).unwrap();
    let fd = p::with_current_process_mut(|p| p.fd_table.alloc_fd(desc))
        .unwrap()
        .unwrap();
    let mut tids = [t::ThreadId(0); t::MAX_THREADS];
    let mut n = 0;
    while let Ok(tid) = t::create_thread(p::get_current_pid(), t::CpuContext::empty(), None, 0) {
        tids[n] = tid;
        n += 1;
    }
    let mut before = 0;
    p::for_each_process(|_| before += 1);
    assert!(matches!(
        crate::vcl::exec::spawn_from_vfs(crate::vfs::bootfs::PATH, &[], &[]),
        Err(crate::vcl::VclError::OutOfMemory)
    ));
    let mut after = 0;
    p::for_each_process(|_| after += 1);
    assert_eq!(before, after);
    for tid in &tids[..n] {
        t::terminate_thread(*tid).unwrap();
    }
    let mut desc = desc;
    let mut magic = [0; 4];
    assert_eq!(crate::vcl::fs::vcl_read(&mut desc, &mut magic).unwrap(), 4);
    assert_eq!(&magic, b"\x7fELF");
    p::with_current_process_mut(|p| p.fd_table.close(fd))
        .unwrap()
        .unwrap();
    assert_eq!(crate::pmm::free_pages_count(), free);
    assert_eq!(crate::heap::stats(), heap);
    crate::serial_write(b"[TEST:M15] exec OOM/failed-spawn inherited-FD rollback PASS\r\n");
}

pub fn run() {
    p::reap_zombies();
    let free = crate::pmm::free_pages_count();
    let heap = crate::heap::stats();
    // Shared open description: final close only; both aliases see one cursor.
    let mut table = crate::vfs::file::FileHandleTable::new();
    let h = table
        .allocate(2, 1, crate::vfs::OpenFlags::READ, 0)
        .unwrap();
    table.retain(h).unwrap();
    table.get_mut(h).unwrap().offset = 11;
    table.free(h).unwrap();
    assert_eq!(table.get(h).unwrap().offset, 11);
    table.free(h).unwrap();
    assert!(table.get(h).is_err());
    for _ in 0..4 {
        let pid = p::create_process("wait-parent", Some(p::ProcessId(1))).unwrap();
        let stack = crate::vcl::KernelStack::new().unwrap();
        let ctx = t::CpuContext::for_kernel(
            parent as *const () as u64,
            stack.top(),
            crate::paging::read_cr3().as_u64(),
        );
        let tid = t::create_thread(pid, ctx, Some(stack), 0).unwrap();
        s::enqueue(tid);
        assert_eq!(p::wait_child(pid.0 as i32, None, false).unwrap(), pid.0);
        let child = p::ProcessId(ORPHAN.load(Ordering::SeqCst));
        assert_eq!(
            p::with_process(child, |p| p.ppid).unwrap(),
            Some(p::ProcessId(1))
        );
        p::reap_zombies();
        assert!(p::with_process(child, |_| ()).is_err());
        assert_eq!(crate::pmm::free_pages_count(), free);
        assert_eq!(crate::heap::stats(), heap);
    }
    // Malformed executable parsing must reject locally and reclaim partial maps.
    let mut elf = crate::vcl::exec::create_test_elf_binary();
    let entry = crate::vcl::memory::USER_ADDR_START as u64 + 0x400078;
    elf[24..32].copy_from_slice(&entry.to_le_bytes());
    elf[80..88].copy_from_slice(&(entry - 120).to_le_bytes());
    elf[88..96].copy_from_slice(&(entry - 120).to_le_bytes());
    elf[68..72].copy_from_slice(&5u32.to_le_bytes());
    for case in 0..10 {
        let mut bad = elf;
        match case {
            0 => bad[6] = 2,
            1 => bad[7] = 9,
            2 => bad[52] = 63,
            3 => bad[54] = 55,
            4 => bad[64..68].copy_from_slice(&crate::vcl::loader::elf::PT_TLS.to_le_bytes()),
            5 => bad[64..68].copy_from_slice(&crate::vcl::loader::elf::PT_DYNAMIC.to_le_bytes()),
            6 => bad[112..120].copy_from_slice(&3u64.to_le_bytes()),
            7 => bad[96..104].copy_from_slice(&257u64.to_le_bytes()),
            8 => bad[24..32].copy_from_slice(&(entry + 1000).to_le_bytes()),
            _ => bad[32..40].copy_from_slice(&u64::MAX.to_le_bytes()),
        }
        assert!(crate::vcl::exec::spawn_process("bad-elf", &bad, &[], &[]).is_err());
        assert_eq!(crate::pmm::free_pages_count(), free);
        assert_eq!(crate::heap::stats(), heap);
    }
    use crate::vcl::ExecutableLoader;
    let mut pe = [0; 128];
    pe[..2].copy_from_slice(b"MZ");
    pe[60..64].copy_from_slice(&64u32.to_le_bytes());
    pe[64..68].copy_from_slice(b"PE\0\0");
    pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
    pe[84..86].copy_from_slice(&32u16.to_le_bytes());
    pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
    for length in 64..120 {
        assert!(crate::vcl::PeLoader.entry_point(&pe[..length]).is_err());
    }
    pe[104..108].copy_from_slice(&1u32.to_le_bytes());
    pe[112..120].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(crate::vcl::PeLoader.entry_point(&pe).is_err());
    let args = crate::vcl::SyscallArgs::new(0, 0, 0, 0, 0, 0);
    assert!(matches!(
        crate::vcl::dispatch_syscall(crate::vcl::AbiTarget::Windows, 1, args),
        Err(crate::vcl::VclError::NotImplemented)
    ));
    assert!(matches!(
        crate::vcl::dispatch_syscall(crate::vcl::AbiTarget::Posix, 1, args),
        Err(crate::vcl::VclError::NotImplemented)
    ));
    crate::serial_write(b"[TEST:M15] ELF/PE rejection/ABI boundaries PASS\r\n");
    crate::serial_write(b"[TEST:M15] wait/adoption/shared-description/reclaim PASS\r\n");
    if !crate::vfs::bootfs::init().expect("bootfs initialization") {
        crate::serial_write(b"[TEST:M15] external ELF SKIP (no fw_cfg file)\r\n");
        return;
    }
    crate::vfs::register_bootfs();
    let handle = crate::vfs::open(
        crate::vfs::bootfs::PATH,
        crate::vfs::OpenFlags::READ,
        0,
        "/",
        &crate::vfs::Credentials::ROOT,
    )
    .unwrap();
    let mut fds = crate::vcl::FdTable::new();
    fds.alloc_fd(crate::vcl::FileDescriptor::VfsFile(handle))
        .unwrap();
    let inherited = fds.inherit().unwrap();
    drop(inherited);
    let mut magic = [0; 4];
    assert_eq!(crate::vfs::read(handle, &mut magic).unwrap(), 4);
    assert_eq!(&magic, b"\x7fELF");
    drop(fds);
    assert!(crate::vfs::read(handle, &mut magic).is_err());
    // Persistent immutable filesystem buffer is part of this baseline, not a process leak.
    let free = crate::pmm::free_pages_count();
    let heap = crate::heap::stats();
    let pid = p::create_process("exec-rollback", Some(p::ProcessId(1))).unwrap();
    let space = crate::vcl::ProcessAddressSpace::new().unwrap();
    let stack = crate::vcl::KernelStack::new().unwrap();
    let ctx = t::CpuContext::for_kernel(
        exec_oom_worker as *const () as u64,
        stack.top(),
        space.cr3().as_u64(),
    );
    let tid = t::create_thread(pid, ctx, Some(stack), 0).unwrap();
    p::with_process_mut(pid, |p| {
        p.address_space = Some(space);
        p.add_thread(tid).unwrap();
    })
    .unwrap();
    s::enqueue(tid);
    p::wait_child(pid.0 as i32, None, false).unwrap();
    p::reap_zombies();
    assert_eq!(crate::pmm::free_pages_count(), free);
    assert_eq!(crate::heap::stats(), heap);
    crate::serial_write(b"[TEST:M15] baseline frames=");
    crate::serial_dec(free as u64);
    crate::serial_write(b" heap-used=");
    crate::serial_dec(heap.0 as u64);
    crate::serial_write(b" processes=1\r\n");
    for _ in 0..2 {
        let pid = crate::vcl::exec::spawn_from_vfs(
            crate::vfs::bootfs::PATH,
            &[crate::vfs::bootfs::PATH],
            &[],
        )
        .unwrap();
        let start = crate::vdba::timer::tick::tick_count();
        while !p::with_process(pid, |p| p.state == p::ProcessState::Zombie).unwrap() {
            assert!(
                crate::vdba::timer::tick::tick_count() - start < 15000,
                "M15 external timeout"
            );
            s::yield_current();
        }
        assert_eq!(
            p::with_process(pid, |p| p.exit_code).unwrap(),
            0,
            "external fixture failed"
        );
        assert_eq!(p::wait_child(pid.0 as i32, None, false).unwrap(), pid.0);
        p::reap_zombies();
        assert_eq!(crate::pmm::free_pages_count(), free);
        assert_eq!(crate::heap::stats(), heap);
    }
    let mut count = 0;
    p::for_each_process(|_| count += 1);
    assert_eq!(count, 1);
    assert_eq!(p::get_current_pid().0, 1);
    assert_eq!(t::get_current_tid().0, 1);
    assert!(t::with_thread(s::idle_tid(), |t| t.state != t::ThreadState::Dead).unwrap());
    crate::serial_write(b"[TEST:M15] final frames=");
    crate::serial_dec(crate::pmm::free_pages_count() as u64);
    crate::serial_write(b" heap-used=");
    crate::serial_dec(crate::heap::stats().0 as u64);
    crate::serial_write(b" processes=1\r\n");
    crate::serial_write(b"[TEST:M15] external ELF/exec/wait/accounting/root-idle PASS\r\n");
}

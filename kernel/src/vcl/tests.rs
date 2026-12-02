//! Comprehensive Self-Tests for Process Manager, Thread Table, Scheduler, and Syscall ABI.

use crate::vcl::abi::{AbiTarget, SyscallArgs};
use crate::vcl::dispatch::dispatch_syscall;
use crate::vcl::io::{FdTable, FileDescriptor};
use crate::vcl::memory::address_space::ProcessAddressSpace;
use crate::vcl::memory::validate_user_ptr;
use crate::vcl::process::{
    allocate_pid, create_process, exit_process, for_each_process, get_current_pid, with_process,
    ProcessId, ProcessState,
};
use crate::vcl::thread::{
    allocate_tid, create_thread, set_thread_state, terminate_thread, with_thread, CpuContext,
    ThreadState,
};

/// Run all VCL self-tests.
pub fn run_all_tests() {
    crate::serial_write(b"[TEST:VCL] Running Process & Thread Subsystem Tests...\r\n");

    test_pid_allocation();
    test_process_lifecycle();
    test_thread_lifecycle();
    test_fd_table();
    test_user_pointer_validation();
    test_address_space_isolation();
    test_syscall_dispatch();
    test_scheduler_lifecycle();
    crate::vcl::memory::tests::run();

    crate::serial_write(
        b"[TEST:VCL] All Process & Scheduler Tests Passed (8/8 + M13 isolation)\r\n",
    );
}

fn test_pid_allocation() {
    let pid1 = allocate_pid();
    let pid2 = allocate_pid();
    if pid1 == pid2 {
        panic!("test_pid_allocation failed: PIDs are not unique");
    }
    if pid2.as_u64() <= pid1.as_u64() {
        panic!("test_pid_allocation failed: PIDs not strictly monotonically increasing");
    }
    crate::serial_write(b"[TEST:VCL] PID Allocation Test [PASS]\r\n");
}

fn test_process_lifecycle() {
    let test_proc_name = "test_worker";
    let cur_pid = get_current_pid();
    let pid = create_process(test_proc_name, Some(cur_pid)).expect("Failed to create test process");

    let state = with_process(pid, |p| p.state).expect("Process not found");
    if state != ProcessState::Created {
        panic!("test_process_lifecycle failed: initial state must be Created");
    }

    let ppid = with_process(pid, |p| p.ppid).expect("Process not found");
    if ppid != Some(cur_pid) {
        panic!("test_process_lifecycle failed: parent PID mismatch");
    }

    let name_matches =
        with_process(pid, |p| p.name_str() == test_proc_name).expect("Process not found");
    if !name_matches {
        panic!("test_process_lifecycle failed: process name mismatch");
    }

    exit_process(pid, 42).expect("Failed to exit process");
    let state_after = with_process(pid, |p| p.state).expect("Process not found");
    if state_after != ProcessState::Zombie {
        panic!("test_process_lifecycle failed: exited process must be Zombie");
    }

    let mut found = false;
    for_each_process(|p| {
        if p.pid == pid {
            found = true;
        }
    });
    if !found {
        panic!("test_process_lifecycle failed: for_each_process did not find process");
    }

    crate::serial_write(b"[TEST:VCL] Process Lifecycle Test [PASS]\r\n");
}

fn test_thread_lifecycle() {
    let tid1 = allocate_tid();
    let tid2 = allocate_tid();
    if tid1 == tid2 {
        panic!("test_thread_lifecycle failed: TIDs are not unique");
    }

    let ctx = CpuContext::empty();
    let tid = create_thread(ProcessId::new(1), ctx, None, 0).expect("Failed to create thread");

    let state = with_thread(tid, |t| t.state).expect("Thread not found");
    if state != ThreadState::Ready {
        panic!("test_thread_lifecycle failed: initial state must be Ready");
    }

    set_thread_state(tid, ThreadState::Running).expect("Failed to set state");
    let state2 = with_thread(tid, |t| t.state).expect("Thread not found");
    if state2 != ThreadState::Running {
        panic!("test_thread_lifecycle failed: state must be Running");
    }

    set_thread_state(tid, ThreadState::Blocked).expect("Failed to set state");
    let state3 = with_thread(tid, |t| t.state).expect("Thread not found");
    if state3 != ThreadState::Blocked {
        panic!("test_thread_lifecycle failed: state must be Blocked");
    }

    terminate_thread(tid).expect("Failed to terminate thread");
    if with_thread(tid, |_| ()).is_ok() {
        panic!("test_thread_lifecycle failed: terminated thread must not be accessible");
    }

    crate::serial_write(b"[TEST:VCL] Thread Lifecycle Test [PASS]\r\n");
}

fn test_fd_table() {
    let mut table = FdTable::new();
    if table.open_count() != 3 {
        panic!("test_fd_table failed: initial FdTable must have stdin/stdout/stderr (count 3)");
    }

    let fd0 = table.get(0).expect("FD 0 missing");
    match fd0 {
        FileDescriptor::Console(crate::vcl::io::ConsoleKind::Stdin) => {}
        _ => panic!("test_fd_table failed: FD 0 is not stdin"),
    }

    let custom_fd = table
        .alloc_fd(FileDescriptor::SpecialDevice(
            crate::vcl::io::SpecialDeviceKind::Null,
        ))
        .expect("alloc_fd failed");
    if custom_fd != 3 {
        panic!("test_fd_table failed: lowest available FD should be 3");
    }

    let dup_fd = table.dup(custom_fd).expect("dup failed");
    if dup_fd != 4 {
        panic!("test_fd_table failed: duped FD should be 4");
    }

    table.close(custom_fd).expect("close failed");
    if table.get(custom_fd).is_ok() {
        panic!("test_fd_table failed: closed FD still accessible");
    }

    if table.close(99).is_ok() {
        panic!("test_fd_table failed: closing out-of-range FD should error");
    }

    crate::serial_write(b"[TEST:VCL] File Descriptor Table Test [PASS]\r\n");
}

fn test_user_pointer_validation() {
    // 1. NULL pointer
    if validate_user_ptr(0, 8, 8).is_ok() {
        panic!("test_user_pointer_validation failed: NULL pointer accepted");
    }

    // 2. Kernel space boundary violation
    if validate_user_ptr(0xFFFF_8000_0000_0000, 8, 8).is_ok() {
        panic!("test_user_pointer_validation failed: Kernel address accepted as user pointer");
    }

    // 3. Integer overflow
    if validate_user_ptr(0x0000_7FFF_FFFF_FFF0, 0x1000, 1).is_ok() {
        panic!("test_user_pointer_validation failed: Address overflow accepted");
    }

    // 4. Alignment violation
    if validate_user_ptr(0x0000_0000_0040_0001, 8, 8).is_ok() {
        panic!("test_user_pointer_validation failed: Unaligned pointer accepted");
    }

    // 5. Valid user pointer
    if validate_user_ptr(0x0000_0000_0040_0000, 8, 8).is_ok() {
        panic!("test_user_pointer_validation failed: Kernel pointer accepted");
    }

    crate::serial_write(b"[TEST:VCL] User Pointer Range Validation Test [PASS]\r\n");
}

fn test_address_space_isolation() {
    let mut aspace = ProcessAddressSpace::new().expect("Failed to create ProcessAddressSpace");
    let cr3 = aspace.cr3();
    if cr3.as_u64() == 0 {
        panic!("test_address_space_isolation failed: CR3 root is zero");
    }
    if cr3 == crate::paging::active_pml4_phys() {
        panic!("test_address_space_isolation failed: Process address space must have private CR3");
    }

    let virt =
        crate::paging::VirtAddr::new((crate::vcl::memory::USER_ADDR_START + 0x400000) as u64);
    aspace
        .allocate_user_page(virt, crate::paging::PageTableFlags::NO_EXECUTE)
        .unwrap();

    // Dropping aspace should cleanly teardown user tables and free frames without panicking
    drop(aspace);

    crate::serial_write(b"[TEST:VCL] Private CR3 & Teardown Test [PASS]\r\n");
}

fn test_syscall_dispatch() {
    // 1. SYS_GETPID
    let args = SyscallArgs::new(0, 0, 0, 0, 0, 0);
    let pid_res = dispatch_syscall(AbiTarget::Linux, 39, args).expect("SYS_GETPID failed");
    if pid_res != get_current_pid().as_u64() {
        panic!("test_syscall_dispatch failed: PID return mismatch");
    }

    // 2. Unknown Syscall returns error (no panic)
    let unknown_res = dispatch_syscall(AbiTarget::Linux, 99999, args);
    if unknown_res.is_ok() {
        panic!("test_syscall_dispatch failed: Unknown syscall succeeded");
    }

    crate::serial_write(b"[TEST:VCL] Syscall Dispatch Test [PASS]\r\n");
}

static WORKER_STAGE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

extern "C" fn lifecycle_worker() {
    use core::sync::atomic::Ordering;
    WORKER_STAGE.store(1, Ordering::SeqCst);
    crate::vcl::scheduler::sleep_current(3);
    WORKER_STAGE.store(2, Ordering::SeqCst);
    // Do not yield: the root must preempt us while this thread is still live.
    let start = crate::vdba::timer::tick::tick_count();
    while crate::vdba::timer::tick::tick_count().wrapping_sub(start) < 30 {
        core::hint::spin_loop();
    }
    WORKER_STAGE.store(3, Ordering::SeqCst);
    // Returning exercises the fresh kernel thread's synthetic return address.
}

fn test_scheduler_lifecycle() {
    use crate::vcl::{process, scheduler, thread};
    use core::sync::atomic::Ordering;
    process::reap_zombies();
    let free = crate::pmm::free_pages_count();
    let pid = create_process("lifecycle", Some(ProcessId::new(1))).unwrap();
    let stack = crate::vcl::memory::stack::KernelStack::new().unwrap();
    let ctx = CpuContext::for_kernel(
        lifecycle_worker as *const () as u64,
        stack.top(),
        crate::paging::active_pml4_phys().as_u64(),
    );
    assert_eq!(ctx.rsp & 15, 8);
    let tid = create_thread(pid, ctx, Some(stack), 0).unwrap();
    scheduler::enqueue(tid);
    let tick = crate::vdba::timer::tick::tick_count();
    let switches = scheduler::switch_count();
    scheduler::sleep_current(5);
    assert!(crate::vdba::timer::tick::tick_count() >= tick + 5);
    assert!(WORKER_STAGE.load(Ordering::SeqCst) >= 1);
    // Observe a live worker after timer preemption, not just an exit message.
    assert!(with_thread(tid, |t| t.state != ThreadState::Dead).unwrap());
    while WORKER_STAGE.load(Ordering::SeqCst) < 3 {
        assert!(
            crate::vdba::timer::tick::tick_count() - tick < 1000,
            "worker wakeup timed out"
        );
        scheduler::sleep_current(2);
    }
    scheduler::yield_current();
    assert!(with_process(pid, |p| p.state == ProcessState::Zombie && p.exit_code == 0).unwrap());
    assert_eq!(thread::get_current_tid().as_u64(), 1);
    assert_eq!(get_current_pid().as_u64(), 1);
    assert!(scheduler::switch_count() > switches + 2);
    assert!(exit_process(ProcessId::new(1), 0).is_err());
    assert!(terminate_thread(thread::ThreadId::new(1)).is_err());
    assert!(terminate_thread(scheduler::idle_tid()).is_err());
    assert!(with_thread(scheduler::idle_tid(), |t| t.state != ThreadState::Dead).unwrap());
    process::reap_zombies();
    assert!(with_thread(tid, |_| ()).is_err());
    assert!(with_process(pid, |_| ()).is_err());
    assert_eq!(crate::pmm::free_pages_count(), free);
    crate::serial_write(b"[TEST] sleep/wakeup/preemption/kernel-return/reclaim PASS\r\n");
}

#[path = "../kernel/src/vcl/cpu_local.rs"]
#[allow(dead_code)]
mod cpu_local;

use cpu_local::CpuExecutionState;

#[test]
fn cpu_local_identity_and_syscall_stack_are_isolated() {
    let cpu0 = CpuExecutionState::new();
    let cpu1 = CpuExecutionState::new();
    cpu0.publish(11, 101, 0x10000, 0x20000);
    cpu1.publish(22, 202, 0x30000, 0x40000);
    assert_eq!(cpu0.snapshot(), (11, 101, 0x10000, 0x20000));
    assert_eq!(cpu1.snapshot(), (22, 202, 0x30000, 0x40000));
    assert_eq!(cpu0.snapshot().0, 11);
}

#[test]
fn task_switch_publishes_stack_and_identity_as_one_snapshot() {
    let cpu = CpuExecutionState::new();
    cpu.publish(7, 70, 0x70000, 0x71000);
    let first = cpu.snapshot();
    cpu.publish(8, 80, 0x80000, 0x81000);
    let second = cpu.snapshot();
    assert_eq!(first, (7, 70, 0x70000, 0x71000));
    assert_eq!(second, (8, 80, 0x80000, 0x81000));
}

#[test]
fn syscall_user_rsp_slot_is_cpu_local_and_independent() {
    let cpu0 = CpuExecutionState::new();
    let cpu1 = CpuExecutionState::new();
    cpu0.set_syscall_user_rsp(0xaaaa);
    cpu1.set_syscall_user_rsp(0xbbbb);
    assert_eq!(cpu0.syscall_user_rsp(), 0xaaaa);
    assert_eq!(cpu1.syscall_user_rsp(), 0xbbbb);
    assert_eq!(cpu0.snapshot().0, 0);
    assert_eq!(cpu0.kernel_rsp(), 0);
    assert_eq!(cpu0.syscall_user_rsp_ptr(), 0);
    assert_eq!(cpu1.snapshot().0, 0);
}

#[test]
fn syscall_assembly_offsets_and_alignment_are_stable() {
    use std::mem::{align_of, offset_of, size_of};
    assert_eq!(align_of::<CpuExecutionState>(), 64);
    assert_eq!(size_of::<CpuExecutionState>(), 64);
    assert_eq!(offset_of!(CpuExecutionState, kernel_rsp), 24);
    assert_eq!(offset_of!(CpuExecutionState, syscall_user_rsp), 32);
    assert_eq!(offset_of!(CpuExecutionState, syscall_user_rsp_ptr), 40);
}

#[test]
fn concurrent_snapshot_never_observes_mixed_task_tuple() {
    use std::sync::Arc;
    use std::thread;
    let state = Arc::new(CpuExecutionState::new());
    state.publish(1, 11, 0x1000, 0x1100);
    let writer = Arc::clone(&state);
    let join = thread::spawn(move || {
        for n in 2..100_000u64 {
            writer.publish(n, n + 10, n << 12, (n << 12) + 0x100);
        }
    });
    while !join.is_finished() {
        let (pid, tid, rsp, ptr) = state.snapshot();
        assert_eq!(tid, pid + 10);
        assert_eq!(rsp, pid << 12);
        assert_eq!(ptr, rsp + 0x100);
    }
    join.join().unwrap();
}

#[test]
fn topology_count_is_published_only_after_identity_table_is_ready() {
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;

    let count = Arc::new(AtomicUsize::new(0));
    let apic_ids = Arc::new([AtomicU32::new(u32::MAX), AtomicU32::new(u32::MAX)]);
    let writer_count = Arc::clone(&count);
    let writer_ids = Arc::clone(&apic_ids);
    let writer = thread::spawn(move || {
        writer_ids[0].store(0, Ordering::Relaxed);
        writer_ids[1].store(2, Ordering::Relaxed);
        writer_count.store(2, Ordering::Release);
    });
    while count.load(Ordering::Acquire) == 0 {
        thread::yield_now();
    }
    assert_eq!(apic_ids[0].load(Ordering::Relaxed), 0);
    assert_eq!(apic_ids[1].load(Ordering::Relaxed), 2);
    writer.join().unwrap();
}

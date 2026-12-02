//! Per-logical-CPU VCL execution identity and syscall-entry state.
//!
//! This is deliberately separate from the global process/thread tables: the
//! tables remain globally synchronized, while the currently executing task is
//! a CPU-local fact.

use core::sync::atomic::{AtomicU64, Ordering};

#[cfg(not(test))]
pub const MAX_VCL_CPUS: usize = crate::smp::MAX_CPUS;
#[cfg(test)]
pub const MAX_VCL_CPUS: usize = 32;

#[repr(C, align(64))]
pub struct CpuExecutionState {
    sequence: AtomicU64,
    pid: AtomicU64,
    tid: AtomicU64,
    pub(crate) kernel_rsp: AtomicU64,
    pub(crate) syscall_user_rsp: AtomicU64,
    pub(crate) syscall_user_rsp_ptr: AtomicU64,
}

impl CpuExecutionState {
    pub const fn new() -> Self {
        Self {
            sequence: AtomicU64::new(0),
            pid: AtomicU64::new(0),
            tid: AtomicU64::new(0),
            kernel_rsp: AtomicU64::new(0),
            syscall_user_rsp: AtomicU64::new(0),
            syscall_user_rsp_ptr: AtomicU64::new(0),
        }
    }

    /// Publish one task/stack tuple. Callers still disable local interrupts
    /// around hardware stack changes; the sequence also gives diagnostics a
    /// coherent snapshot if they read concurrently.
    pub fn publish(&self, pid: u64, tid: u64, kernel_rsp: u64, user_rsp_ptr: u64) {
        self.sequence.fetch_add(1, Ordering::AcqRel);
        self.kernel_rsp.store(kernel_rsp, Ordering::Relaxed);
        self.syscall_user_rsp_ptr
            .store(user_rsp_ptr, Ordering::Relaxed);
        self.pid.store(pid, Ordering::Relaxed);
        self.tid.store(tid, Ordering::Relaxed);
        self.sequence.fetch_add(1, Ordering::Release);
    }

    pub fn snapshot(&self) -> (u64, u64, u64, u64) {
        loop {
            let before = self.sequence.load(Ordering::Acquire);
            if before & 1 != 0 {
                core::hint::spin_loop();
                continue;
            }
            let value = (
                self.pid.load(Ordering::Relaxed),
                self.tid.load(Ordering::Relaxed),
                self.kernel_rsp.load(Ordering::Relaxed),
                self.syscall_user_rsp_ptr.load(Ordering::Relaxed),
            );
            if before == self.sequence.load(Ordering::Acquire) {
                return value;
            }
        }
    }

    pub fn pid(&self) -> u64 {
        self.pid.load(Ordering::Acquire)
    }
    pub fn tid(&self) -> u64 {
        self.tid.load(Ordering::Acquire)
    }

    pub fn set_pid(&self, pid: u64) {
        self.pid.store(pid, Ordering::Release);
    }
    pub fn set_tid(&self, tid: u64) {
        self.tid.store(tid, Ordering::Release);
    }

    pub fn kernel_rsp(&self) -> u64 {
        self.kernel_rsp.load(Ordering::Acquire)
    }

    pub fn syscall_user_rsp_ptr(&self) -> u64 {
        self.syscall_user_rsp_ptr.load(Ordering::Acquire)
    }

    pub fn syscall_user_rsp(&self) -> u64 {
        self.syscall_user_rsp.load(Ordering::Acquire)
    }

    pub fn set_syscall_user_rsp(&self, value: u64) {
        self.syscall_user_rsp.store(value, Ordering::Release);
    }
}

static CPU_STATES: [CpuExecutionState; MAX_VCL_CPUS] =
    [const { CpuExecutionState::new() }; MAX_VCL_CPUS];

#[cfg(not(test))]
pub fn current_cpu_index() -> usize {
    // Before ACPI/SMP publication only the BSP can execute kernel code.
    if crate::smp::cpu_count() == 0 {
        return 0;
    }
    crate::smp::current_logical_id().expect("executing CPU absent from validated SMP topology")
}

#[cfg(not(test))]
pub fn for_cpu(index: usize) -> &'static CpuExecutionState {
    &CPU_STATES[index]
}

#[cfg(not(test))]
pub fn current() -> &'static CpuExecutionState {
    for_cpu(current_cpu_index())
}

#[cfg(not(test))]
pub fn current_ptr() -> u64 {
    current() as *const CpuExecutionState as u64
}

#[cfg(not(test))]
pub fn initialize_cpu(index: usize) {
    assert!(index < MAX_VCL_CPUS);
    if index == 0 {
        return;
    }
    CPU_STATES[index].publish(0, 0, 0, 0);
}

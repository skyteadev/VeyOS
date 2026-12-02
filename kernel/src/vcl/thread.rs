//! VCL Thread abstraction, TID allocation, CPU execution context, and thread table.

use crate::heap::IrqSpinlock;
use crate::vcl::error::{VclError, VclResult};
use crate::vcl::memory::stack::KernelStack;
use crate::vcl::process::ProcessId;
use core::sync::atomic::{AtomicU64, Ordering};

pub const MAX_THREADS: usize = 64;
pub const DEFAULT_TIME_SLICE_TICKS: u32 = 10; // 10 ms quantum

/// Strongly-typed Thread Identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct ThreadId(pub u64);

impl ThreadId {
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    pub const fn as_u64(self) -> u64 {
        self.0
    }

    pub const fn as_u32(self) -> u32 {
        self.0 as u32
    }
}

/// Operational state of a thread in the scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadState {
    Ready,
    Running,
    Blocked,
    Dead,
}

/// Hardware register state preserved across context switches and interrupts.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuContext {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
    pub cr3: u64,
}

impl CpuContext {
    pub const fn empty() -> Self {
        Self {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: 0,
            r11: 0,
            r10: 0,
            r9: 0,
            r8: 0,
            rbp: 0,
            rdi: 0,
            rsi: 0,
            rdx: 0,
            rcx: 0,
            rbx: 0,
            rax: 0,
            rip: 0,
            cs: 0x08,
            rflags: 0x202, // IF=1
            rsp: 0,
            ss: 0x10,
            cr3: 0,
        }
    }

    /// Create context for a Ring 3 user thread.
    pub fn for_user(entry_point: u64, user_rsp: u64, user_cs: u64, user_ds: u64, cr3: u64) -> Self {
        Self {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: 0,
            r11: 0,
            r10: 0,
            r9: 0,
            r8: 0,
            rbp: 0,
            rdi: 0,
            rsi: 0,
            rdx: 0,
            rcx: 0,
            rbx: 0,
            rax: 0,
            rip: entry_point,
            cs: user_cs,
            rflags: 0x202, // IF=1
            rsp: user_rsp,
            ss: user_ds,
            cr3,
        }
    }

    /// Create context for a Ring 0 kernel thread.
    pub fn for_kernel(entry_point: u64, kstack_top: u64, cr3: u64) -> Self {
        assert_eq!(kstack_top & 15, 0);
        // KernelStack::new owns and initializes the synthetic return slot.
        Self {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: 0,
            r11: 0,
            r10: 0,
            r9: 0,
            r8: 0,
            rbp: 0,
            rdi: 0,
            rsi: 0,
            rdx: 0,
            rcx: 0,
            rbx: 0,
            rax: 0,
            rip: entry_point,
            cs: 0x08,
            rflags: 0x202, // IF=1
            rsp: kstack_top - 8,
            ss: 0x10,
            cr3,
        }
    }

    /// Convert from an in-flight kernel interrupt frame and CR3 to an authoritative CpuContext.
    pub fn from_interrupt_frame(frame: &InterruptFrame, cr3: u64) -> Self {
        Self {
            r15: frame.r15,
            r14: frame.r14,
            r13: frame.r13,
            r12: frame.r12,
            r11: frame.r11,
            r10: frame.r10,
            r9: frame.r9,
            r8: frame.r8,
            rbp: frame.rbp,
            rdi: frame.rdi,
            rsi: frame.rsi,
            rdx: frame.rdx,
            rcx: frame.rcx,
            rbx: frame.rbx,
            rax: frame.rax,
            rip: frame.rip,
            cs: frame.cs,
            rflags: frame.rflags,
            rsp: frame.rsp,
            ss: frame.ss,
            cr3,
        }
    }

    /// Convert this CpuContext to a standard 160-byte interrupt stack frame.
    pub fn to_interrupt_frame(&self) -> InterruptFrame {
        InterruptFrame {
            r15: self.r15,
            r14: self.r14,
            r13: self.r13,
            r12: self.r12,
            r11: self.r11,
            r10: self.r10,
            r9: self.r9,
            r8: self.r8,
            rbp: self.rbp,
            rdi: self.rdi,
            rsi: self.rsi,
            rdx: self.rdx,
            rcx: self.rcx,
            rbx: self.rbx,
            rax: self.rax,
            rip: self.rip,
            cs: self.cs,
            rflags: self.rflags,
            rsp: self.rsp,
            ss: self.ss,
        }
    }
}

/// Complete hardware & software register frame saved on the kernel stack during an interrupt.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InterruptFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

/// Thread Control Block (TCB) representation.
pub struct Thread {
    pub tid: ThreadId,
    pub pid: ProcessId,
    pub state: ThreadState,
    pub context: CpuContext,
    pub runtime: crate::vcl::arch::x86_64::runtime::RuntimeState,
    pub kernel_stack: Option<KernelStack>,
    pub user_stack_top: u64,
    /// Per-thread user RSP copy retained for diagnostics and context snapshots.
    /// The syscall entry scratch itself is per-CPU and lives in CpuExecutionState.
    pub syscall_user_rsp: u64,
    pub time_slice: u32,
    pub priority: u8,
    pub wake_tick: u64,
    pub used: bool,
}

impl Thread {
    pub const fn empty() -> Self {
        Self {
            tid: ThreadId(0),
            pid: ProcessId(0),
            state: ThreadState::Dead,
            context: CpuContext::empty(),
            runtime: crate::vcl::arch::x86_64::runtime::RuntimeState::new(),
            kernel_stack: None,
            user_stack_top: 0,
            syscall_user_rsp: 0,
            time_slice: DEFAULT_TIME_SLICE_TICKS,
            priority: 10,
            wake_tick: 0,
            used: false,
        }
    }

    pub fn is_runnable(&self) -> bool {
        self.used && self.state == ThreadState::Ready
    }
}

static THREAD_LOCK: IrqSpinlock = IrqSpinlock::new();
static mut THREAD_TABLE: [Thread; MAX_THREADS] = [
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
    Thread::empty(),
];

static NEXT_TID: AtomicU64 = AtomicU64::new(1);

/// Allocate the next available ThreadId.
pub fn allocate_tid() -> ThreadId {
    ThreadId::new(NEXT_TID.fetch_add(1, Ordering::Relaxed))
}

/// Return current active ThreadId.
pub fn get_current_tid() -> ThreadId {
    ThreadId::new(crate::vcl::cpu_local::current().tid())
}

/// Set the currently active ThreadId.
pub fn set_current_tid(tid: ThreadId) {
    crate::vcl::cpu_local::current().set_tid(tid.as_u64());
}

/// Create a new thread in the thread table.
pub fn create_thread(
    pid: ProcessId,
    context: CpuContext,
    kernel_stack: Option<KernelStack>,
    user_stack_top: u64,
) -> VclResult<ThreadId> {
    let rflags = THREAD_LOCK.lock();
    let tid = allocate_tid();

    unsafe {
        for slot in THREAD_TABLE.iter_mut() {
            if !slot.used {
                *slot = Thread {
                    tid,
                    pid,
                    state: ThreadState::Ready,
                    context,
                    runtime: crate::vcl::arch::x86_64::runtime::RuntimeState::new(),
                    kernel_stack,
                    user_stack_top,
                    syscall_user_rsp: 0,
                    time_slice: DEFAULT_TIME_SLICE_TICKS,
                    priority: 10,
                    wake_tick: 0,
                    used: true,
                };
                THREAD_LOCK.unlock(rflags);
                return Ok(tid);
            }
        }
    }

    THREAD_LOCK.unlock(rflags);
    Err(VclError::OutOfMemory)
}

/// Execute a closure with an immutable reference to a thread.
pub fn with_thread<R, F: FnOnce(&Thread) -> R>(tid: ThreadId, f: F) -> VclResult<R> {
    let rflags = THREAD_LOCK.lock();
    unsafe {
        for slot in THREAD_TABLE.iter() {
            if slot.used && slot.tid == tid {
                let res = f(slot);
                THREAD_LOCK.unlock(rflags);
                return Ok(res);
            }
        }
    }
    THREAD_LOCK.unlock(rflags);
    Err(VclError::ProcessNotFound)
}

/// Execute a closure with a mutable reference to a thread.
pub fn with_thread_mut<R, F: FnOnce(&mut Thread) -> R>(tid: ThreadId, f: F) -> VclResult<R> {
    let rflags = THREAD_LOCK.lock();
    unsafe {
        for slot in THREAD_TABLE.iter_mut() {
            if slot.used && slot.tid == tid {
                let res = f(slot);
                THREAD_LOCK.unlock(rflags);
                return Ok(res);
            }
        }
    }
    THREAD_LOCK.unlock(rflags);
    Err(VclError::ProcessNotFound)
}

/// Set thread state.
pub fn set_thread_state(tid: ThreadId, state: ThreadState) -> VclResult<()> {
    with_thread_mut(tid, |t| {
        t.state = state;
    })
}

/// Mark thread as dead and free its resources.
pub fn terminate_thread(tid: ThreadId) -> VclResult<()> {
    if crate::vcl::scheduler::is_permanent_thread(tid) {
        return Err(VclError::PermissionDenied);
    }
    let rflags = THREAD_LOCK.lock();
    unsafe {
        for slot in THREAD_TABLE.iter_mut() {
            if slot.used && slot.tid == tid {
                slot.state = ThreadState::Dead;
                // Keep the executing stack/context until another thread reaps it.
                if slot.tid != get_current_tid() {
                    slot.kernel_stack = None;
                    slot.used = false;
                }
                THREAD_LOCK.unlock(rflags);
                return Ok(());
            }
        }
    }
    THREAD_LOCK.unlock(rflags);
    Err(VclError::ProcessNotFound)
}

/// Terminate all threads belonging to a process.
pub fn terminate_process_threads(pid: ProcessId) {
    if pid == ProcessId::new(1) {
        return;
    }
    let rflags = THREAD_LOCK.lock();
    unsafe {
        for slot in THREAD_TABLE.iter_mut() {
            if slot.used && slot.pid == pid {
                slot.state = ThreadState::Dead;
                // Keep the executing stack/context until another thread reaps it.
                if slot.tid != get_current_tid() {
                    slot.kernel_stack = None;
                    slot.used = false;
                }
            }
        }
    }
    THREAD_LOCK.unlock(rflags);
}

/// Find and wake sleeping threads whose wake_tick has passed.
pub fn for_each_sleeping_thread<F: FnMut(ThreadId)>(now: u64, mut f: F) {
    let mut ready = [ThreadId(0); MAX_THREADS];
    let mut count = 0;
    let flags = THREAD_LOCK.lock();
    unsafe {
        for slot in THREAD_TABLE.iter_mut() {
            if slot.used
                && slot.state == ThreadState::Blocked
                && slot.wake_tick != 0
                && slot.wake_tick <= now
            {
                slot.wake_tick = 0;
                ready[count] = slot.tid;
                count += 1;
            }
        }
    }
    THREAD_LOCK.unlock(flags);
    for tid in ready[..count].iter().copied() {
        f(tid);
    }
}

/// Reclaim only contexts whose stacks are no longer executing.
pub fn reap_dead_threads() {
    let flags = THREAD_LOCK.lock();
    unsafe {
        for slot in THREAD_TABLE.iter_mut() {
            if slot.used && slot.state == ThreadState::Dead && slot.tid != get_current_tid() {
                slot.kernel_stack = None;
                slot.used = false;
            }
        }
    }
    THREAD_LOCK.unlock(flags);
}

// RET from a fresh C entry leaves RSP 0 mod 16. CALL supplies the alignment
// expected by the C exit wrapper; a direct RET into a Rust function would not.
#[unsafe(naked)]
pub(crate) extern "C" fn kernel_thread_return() -> ! {
    core::arch::naked_asm!("call {exit}", "ud2", exit = sym kernel_thread_exit);
}
extern "C" fn kernel_thread_exit() -> ! {
    crate::vcl::scheduler::exit_current(0)
}

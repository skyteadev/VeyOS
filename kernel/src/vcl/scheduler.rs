//! VCL Preemptive Round-Robin Scheduler.
//!
//! Handles timer-driven thread preemption, voluntary yielding, sleep queues,
//! and CPU context switching between Ring 0 and Ring 3 execution contexts.

use crate::heap::IrqSpinlock;
use crate::vcl::arch::x86_64::{publish_current_task, switch_context};
use crate::vcl::process::{exit_process, get_current_pid, ProcessId};
use crate::vcl::thread::{
    get_current_tid, set_thread_state, terminate_thread, with_thread, with_thread_mut, CpuContext,
    ThreadId, ThreadState, DEFAULT_TIME_SLICE_TICKS,
};

pub const MAX_READY_QUEUE: usize = 64;

#[inline]
fn vcl_scheduler_cpu_allowed() -> bool {
    crate::vcl::cpu_local::current_cpu_index() == 0
}

/// Ready Queue ring buffer for runnable threads.
struct ReadyQueue {
    entries: [ThreadId; MAX_READY_QUEUE],
    head: usize,
    tail: usize,
    count: usize,
}

impl ReadyQueue {
    const fn new() -> Self {
        Self {
            entries: [ThreadId(0); MAX_READY_QUEUE],
            head: 0,
            tail: 0,
            count: 0,
        }
    }

    fn push(&mut self, tid: ThreadId) -> bool {
        if self.count >= MAX_READY_QUEUE {
            return false;
        }
        // Do not add duplicates
        for i in 0..self.count {
            let idx = (self.head + i) % MAX_READY_QUEUE;
            if self.entries[idx] == tid {
                return true;
            }
        }
        self.entries[self.tail] = tid;
        self.tail = (self.tail + 1) % MAX_READY_QUEUE;
        self.count += 1;
        true
    }

    fn pop(&mut self) -> Option<ThreadId> {
        if self.count == 0 {
            return None;
        }
        let tid = self.entries[self.head];
        self.head = (self.head + 1) % MAX_READY_QUEUE;
        self.count -= 1;
        Some(tid)
    }

    fn remove(&mut self, tid: ThreadId) {
        let mut new_queue = Self::new();
        while let Some(item) = self.pop() {
            if item != tid {
                new_queue.push(item);
            }
        }
        *self = new_queue;
    }

    #[allow(dead_code)]
    fn is_empty(&self) -> bool {
        self.count == 0
    }
}

/// Global Preemptive Scheduler State.
pub struct Scheduler {
    ready_queue: ReadyQueue,
    idle_tid: Option<ThreadId>,
    initialized: bool,
}

static IDLE_TID: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static SWITCHES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static SCHEDULER_LOCK: IrqSpinlock = IrqSpinlock::new();
static mut SCHEDULER: Scheduler = Scheduler {
    ready_queue: ReadyQueue::new(),
    idle_tid: None,
    initialized: false,
};

/// Kernel Idle thread entry loop.
extern "C" fn idle_thread_entry() -> ! {
    loop {
        unsafe {
            core::arch::asm!("sti; hlt", options(nomem, nostack));
        }
    }
}

/// Initialize the Preemptive Scheduler.
pub fn init(bootstrap_stack_top: u64) {
    let rflags = SCHEDULER_LOCK.lock();

    unsafe {
        if SCHEDULER.initialized {
            SCHEDULER_LOCK.unlock(rflags);
            return;
        }

        // 1. Create root kernel thread for Shell (TID 1, PID 1)
        let root_tid = ThreadId::new(1);
        let root_ctx = CpuContext::empty();
        let bootstrap_stack = crate::vcl::memory::stack::KernelStack::borrowed(bootstrap_stack_top);
        let _ = crate::vcl::thread::create_thread(
            ProcessId::new(1),
            root_ctx,
            Some(bootstrap_stack),
            0,
        );
        let _ = set_thread_state(root_tid, ThreadState::Running);
        crate::vcl::process::with_process_mut(ProcessId::new(1), |p| p.add_thread(root_tid))
            .unwrap()
            .unwrap();
        let ptr = with_thread_mut(root_tid, |t| &mut t.syscall_user_rsp as *mut u64).unwrap();
        publish_current_task(1, root_tid.as_u64(), bootstrap_stack_top, ptr);

        // 2. Create permanent idle thread (PID 1)
        let idle_kstack =
            crate::vcl::memory::stack::KernelStack::new().expect("Failed to alloc idle stack");
        let idle_top = idle_kstack.top();
        let idle_ctx = CpuContext::for_kernel(
            idle_thread_entry as *const () as usize as u64,
            idle_top,
            crate::paging::active_pml4_phys().as_u64(),
        );
        let idle_tid =
            crate::vcl::thread::create_thread(ProcessId::new(1), idle_ctx, Some(idle_kstack), 0)
                .expect("Failed to create idle thread");
        let _ = set_thread_state(idle_tid, ThreadState::Ready);
        crate::vcl::process::with_process_mut(ProcessId::new(1), |p| p.add_thread(idle_tid))
            .unwrap()
            .unwrap();
        SCHEDULER.idle_tid = Some(idle_tid);
        IDLE_TID.store(idle_tid.as_u64(), core::sync::atomic::Ordering::Relaxed);

        SCHEDULER.initialized = true;
    }

    SCHEDULER_LOCK.unlock(rflags);
    crate::serial_write(b"[KERN] scheduler=ready\r\n");
}

/// Enqueue a thread into the ready queue.
pub fn enqueue(tid: ThreadId) {
    if !vcl_scheduler_cpu_allowed() {
        crate::serial_write(b"[VCL] refused VCL enqueue on non-BSP CPU\r\n");
        return;
    }
    let rflags = SCHEDULER_LOCK.lock();
    let _ = set_thread_state(tid, ThreadState::Ready);
    unsafe {
        SCHEDULER.ready_queue.push(tid);
    }
    SCHEDULER_LOCK.unlock(rflags);
}

/// Periodic timer tick callback invoked from the LAPIC timer ISR.
pub fn on_timer_tick() {
    if !vcl_scheduler_cpu_allowed() {
        return;
    }
    let cur_tid = get_current_tid();
    let now = crate::vdba::timer::tick::tick_count();

    // Check and wake sleeping threads
    crate::vcl::thread::for_each_sleeping_thread(now, |tid| {
        wake_thread(tid);
    });

    let _ = with_thread_mut(cur_tid, |t| {
        if t.time_slice > 0 {
            t.time_slice -= 1;
        }
    });

    // Check if current thread timeslice expired
    let expired = with_thread(cur_tid, |t| t.time_slice == 0).unwrap_or(false);

    if expired {
        let _ = with_thread_mut(cur_tid, |t| {
            t.time_slice = DEFAULT_TIME_SLICE_TICKS;
        });
        schedule();
    }
}

/// Periodic timer tick callback invoked with the active CPU interrupt frame.
/// Saves the interrupted thread's authoritative CpuContext and performs preemption.
pub fn on_timer_tick_frame(frame: &mut crate::vcl::thread::InterruptFrame) {
    if !vcl_scheduler_cpu_allowed() {
        return;
    }
    if unsafe { !SCHEDULER.initialized } {
        return;
    }
    let cur_tid = get_current_tid();
    let now = crate::vdba::timer::tick::tick_count();

    // Check and wake sleeping threads
    crate::vcl::thread::for_each_sleeping_thread(now, |tid| {
        wake_thread(tid);
    });

    let cur_cr3 = crate::paging::read_cr3().as_u64();

    // Save current thread's authoritative context from the interrupt frame
    let _ = with_thread_mut(cur_tid, |t| {
        t.context = CpuContext::from_interrupt_frame(frame, cur_cr3);
        if t.time_slice > 0 {
            t.time_slice -= 1;
        }
    });

    // Check if current thread timeslice expired
    let expired = with_thread(cur_tid, |t| t.time_slice == 0).unwrap_or(false);

    if expired {
        let _ = with_thread_mut(cur_tid, |t| {
            t.time_slice = DEFAULT_TIME_SLICE_TICKS;
        });
        schedule_frame(frame);
    }
}

/// Preemptive scheduler invoked during timer interrupt preemption.
/// Updates the interrupt stack frame so that `iretq` directly restores the next thread's context.
pub fn schedule_frame(frame: &mut crate::vcl::thread::InterruptFrame) {
    if !vcl_scheduler_cpu_allowed() {
        return;
    }
    let cur_tid = get_current_tid();
    let rflags = SCHEDULER_LOCK.lock();

    unsafe {
        if !SCHEDULER.initialized {
            SCHEDULER_LOCK.unlock(rflags);
            return;
        }

        // 1. If current thread is still Running, transition to Ready and push to ready queue
        if let Ok(cur_state) = with_thread(cur_tid, |t| t.state) {
            if cur_state == ThreadState::Running {
                let _ = set_thread_state(cur_tid, ThreadState::Ready);
                if Some(cur_tid) != SCHEDULER.idle_tid {
                    SCHEDULER.ready_queue.push(cur_tid);
                }
            }
        }

        // 2. Dequeue next runnable thread
        let mut next_tid_opt = None;
        while let Some(candidate) = SCHEDULER.ready_queue.pop() {
            if let Ok(is_runnable) = with_thread(candidate, |t| t.is_runnable()) {
                if is_runnable {
                    next_tid_opt = Some(candidate);
                    break;
                }
            }
        }

        let next_tid = next_tid_opt.unwrap_or_else(|| SCHEDULER.idle_tid.unwrap_or(cur_tid));

        if next_tid == cur_tid {
            let _ = set_thread_state(cur_tid, ThreadState::Running);
            SCHEDULER_LOCK.unlock(rflags);
            return;
        }

        // 3. Switch to next thread
        let _ = set_thread_state(next_tid, ThreadState::Running);
        let next_pid = with_thread(next_tid, |t| t.pid).unwrap_or(ProcessId::new(1));
        let next_kstack_top = with_thread(next_tid, |t| {
            t.kernel_stack.as_ref().map(|k| k.top()).unwrap_or(0)
        })
        .unwrap_or(0);

        crate::vcl::arch::x86_64::runtime::switch(cur_tid, next_tid);
        PREEMPT_SWITCHES.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        SWITCHES.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let next_scratch_ptr = with_thread_mut(next_tid, |t| &mut t.syscall_user_rsp as *mut u64)
            .unwrap_or(core::ptr::null_mut());
        assert_ne!(
            next_kstack_top, 0,
            "scheduled VCL task lacks an owned kernel stack"
        );
        publish_current_task(
            next_pid.as_u64(),
            next_tid.as_u64(),
            next_kstack_top,
            next_scratch_ptr,
        );

        let next_ctx = with_thread(next_tid, |t| t.context).unwrap_or(CpuContext::empty());

        // This path is reached from the LAPIC interrupt-gate frame, which
        // clears IF on entry. `rflags` therefore has IF=0 and unlock cannot
        // reopen the interval between publishing current-task state and
        // replacing the authoritative IRET frame below.
        SCHEDULER_LOCK.unlock(rflags);

        // Switch address space (CR3) if necessary
        if next_ctx.cr3 != 0 {
            let cur_cr3 = crate::paging::read_cr3().as_u64();
            if next_ctx.cr3 != cur_cr3 {
                crate::paging::write_cr3(crate::paging::PhysAddr(next_ctx.cr3));
            }
        }

        // Write next thread's authoritative context directly into the interrupt return frame
        *frame = next_ctx.to_interrupt_frame();
    }
}

/// Core scheduling algorithm: select next runnable thread and switch context.
pub fn schedule() {
    if !vcl_scheduler_cpu_allowed() {
        return;
    }
    let cur_tid = get_current_tid();
    let rflags = SCHEDULER_LOCK.lock();

    unsafe {
        if !SCHEDULER.initialized {
            SCHEDULER_LOCK.unlock(rflags);
            return;
        }

        // 1. If current thread is still Running, transition to Ready and push to ready queue
        if let Ok(cur_state) = with_thread(cur_tid, |t| t.state) {
            if cur_state == ThreadState::Running {
                let _ = set_thread_state(cur_tid, ThreadState::Ready);
                if Some(cur_tid) != SCHEDULER.idle_tid {
                    SCHEDULER.ready_queue.push(cur_tid);
                }
            }
        }

        // 2. Dequeue next runnable thread
        let mut next_tid_opt = None;
        while let Some(candidate) = SCHEDULER.ready_queue.pop() {
            if let Ok(is_runnable) = with_thread(candidate, |t| t.is_runnable()) {
                if is_runnable {
                    next_tid_opt = Some(candidate);
                    break;
                }
            }
        }

        // Fallback to idle thread if no user/kernel threads are ready
        let next_tid = next_tid_opt.unwrap_or_else(|| SCHEDULER.idle_tid.unwrap_or(cur_tid));

        if next_tid == cur_tid {
            let _ = set_thread_state(cur_tid, ThreadState::Running);
            SCHEDULER_LOCK.unlock(rflags);
            return;
        }

        // 3. Prepare next thread execution
        let _ = set_thread_state(next_tid, ThreadState::Running);
        let next_pid = with_thread(next_tid, |t| t.pid).unwrap_or(ProcessId::new(1));
        let next_kstack_top = with_thread(next_tid, |t| {
            t.kernel_stack.as_ref().map(|k| k.top()).unwrap_or(0)
        })
        .unwrap_or(0);

        crate::vcl::arch::x86_64::runtime::switch(cur_tid, next_tid);
        SWITCHES.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        // Update per-thread syscall user RSP scratch pointer
        let next_scratch_ptr = with_thread_mut(next_tid, |t| &mut t.syscall_user_rsp as *mut u64)
            .unwrap_or(core::ptr::null_mut());
        assert_ne!(
            next_kstack_top, 0,
            "scheduled VCL task lacks an owned kernel stack"
        );
        publish_current_task(
            next_pid.as_u64(),
            next_tid.as_u64(),
            next_kstack_top,
            next_scratch_ptr,
        );

        // Retrieve mutable context pointers
        let prev_ctx_ptr = with_thread_mut(cur_tid, |t| &mut t.context as *mut CpuContext)
            .unwrap_or(core::ptr::null_mut());
        let next_ctx_ptr =
            with_thread(next_tid, |t| &t.context as *const CpuContext).unwrap_or(core::ptr::null());

        assert!(!prev_ctx_ptr.is_null() && !next_ctx_ptr.is_null());
        SCHEDULER_LOCK.unlock(0);
        switch_context(prev_ctx_ptr, next_ctx_ptr);
        if rflags & (1 << 9) != 0 {
            core::arch::asm!("sti", options(nomem, nostack));
        }
    }
}

/// Cooperative yield: voluntarily give up remaining timeslice to next ready thread.
pub fn yield_current() {
    let cur_tid = get_current_tid();
    let _ = with_thread_mut(cur_tid, |t| {
        t.time_slice = DEFAULT_TIME_SLICE_TICKS;
    });
    schedule();
}

/// Put current thread to sleep for specified ticks.
pub fn sleep_current(ticks: u64) {
    let cur_tid = get_current_tid();
    let now = crate::vdba::timer::tick::tick_count();
    let _ = with_thread_mut(cur_tid, |t| {
        t.state = ThreadState::Blocked;
        t.wake_tick = now.saturating_add(ticks);
    });
    schedule();
}

/// Block current thread until explicitly awakened.
pub fn block_current() {
    let cur_tid = get_current_tid();
    let _ = set_thread_state(cur_tid, ThreadState::Blocked);
    schedule();
}

/// Wake a blocked thread and re-enqueue it in the ready queue.
pub fn wake_thread(tid: ThreadId) -> bool {
    let rflags = SCHEDULER_LOCK.lock();
    let blocked = with_thread(tid, |t| t.state == ThreadState::Blocked).unwrap_or(false);
    if blocked {
        let _ = set_thread_state(tid, ThreadState::Ready);
        unsafe {
            SCHEDULER.ready_queue.push(tid);
        }
    }
    SCHEDULER_LOCK.unlock(rflags);
    blocked
}

/// Terminate the currently running thread and process.
pub fn exit_current(exit_code: i32) -> ! {
    let cur_tid = get_current_tid();
    let cur_pid = get_current_pid();

    crate::serial_write(b"[PROC] pid=");
    crate::serial_dec(cur_pid.as_u64());
    crate::serial_write(b" -> exited code=");
    crate::serial_dec(exit_code as u64);
    crate::serial_write(b"\r\n");

    let _ = exit_process(cur_pid, exit_code);
    let _ = terminate_thread(cur_tid);

    let rflags = SCHEDULER_LOCK.lock();
    unsafe {
        SCHEDULER.ready_queue.remove(cur_tid);
    }
    SCHEDULER_LOCK.unlock(rflags);

    schedule();
    panic!("dead thread resumed");
}

pub fn is_permanent_thread(tid: ThreadId) -> bool {
    // Callers must not hold THREAD_LOCK. Boot establishes these IDs once.
    tid == ThreadId::new(1) || tid.as_u64() == IDLE_TID.load(core::sync::atomic::Ordering::Relaxed)
}

pub fn switch_count() -> u64 {
    SWITCHES.load(core::sync::atomic::Ordering::Relaxed)
}
pub fn idle_tid() -> ThreadId {
    ThreadId::new(IDLE_TID.load(core::sync::atomic::Ordering::Relaxed))
}

static PREEMPT_SWITCHES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
pub(crate) fn preempt_switch_count() -> u64 {
    PREEMPT_SWITCHES.load(core::sync::atomic::Ordering::Relaxed)
}

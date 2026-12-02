//! Pinned kernel-worker scheduler for CPUs brought online by M19.0.
//!
//! This scheduler is deliberately separate from VCL's BSP-only process scheduler.
//! Tasks have one immutable CPU owner and must not use heap, VFS/VDFS, graphics,
//! syscalls, process-table operations, or mutable driver state.

mod queue;

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use queue::{PushError, RunQueue};

pub const MAX_KERNEL_TASKS: usize = 64;
const MAX_TASKS_PER_CPU: usize = queue::RUN_QUEUE_CAPACITY;
const TASK_STACK_PAGES: usize = 4;
const IDLE_TASK: u8 = u8::MAX;
const NO_TASK: u8 = u8::MAX;
const CPU_QUANTUM_TICKS: u32 = 5;
const AP_TIMER_HZ: u64 = 1000;
const TASK_FREE: u8 = 0;
const TASK_PREPARED: u8 = 1;
const TASK_RUNNABLE: u8 = 2;
const TASK_RUNNING: u8 = 3;
const TASK_BLOCKED: u8 = 4;
const TASK_EXITING: u8 = 5;

static SCHEDULING_DISABLED: AtomicBool = AtomicBool::new(false);
static AP_TIMER_INITIALIZED: AtomicBool = AtomicBool::new(false);
static WORKER_TEST_ACTIVE: AtomicBool = AtomicBool::new(false);
static WORKER_TEST_TOTAL: AtomicU32 = AtomicU32::new(0);
static WORKER_TEST_STARTED: AtomicU32 = AtomicU32::new(0);
static WORKER_TEST_START_COUNT: [AtomicU32; MAX_TASKS_PER_CPU * 2] =
    [const { AtomicU32::new(0) }; MAX_TASKS_PER_CPU * 2];
static WORKER_TEST_REAPED: AtomicU32 = AtomicU32::new(0);
static WORKER_TEST_DUPLICATES: AtomicU32 = AtomicU32::new(0);
static WORKER_TEST_WRONG_CPU: AtomicU32 = AtomicU32::new(0);
static WORKER_TEST_SHARED: AtomicU64 = AtomicU64::new(0);
static WORKER_TEST_LOCKED: AtomicU64 = AtomicU64::new(0);
static WORKER_TEST_TIMER_SWITCHES: AtomicU64 = AtomicU64::new(0);
static WORKER_TEST_LOCK: AtomicBool = AtomicBool::new(false);
static WORKER_TEST_BLOCKED: AtomicBool = AtomicBool::new(false);
static WORKER_TEST_WAKE_RESULT: AtomicBool = AtomicBool::new(false);
static WORKER_TEST_WAKE_TARGET: AtomicU8 = AtomicU8::new(NO_TASK);
static WORKER_TEST_START: [AtomicU64; MAX_TASKS_PER_CPU * 2] =
    [const { AtomicU64::new(0) }; MAX_TASKS_PER_CPU * 2];
static WORKER_TEST_END: [AtomicU64; MAX_TASKS_PER_CPU * 2] =
    [const { AtomicU64::new(0) }; MAX_TASKS_PER_CPU * 2];

#[derive(Clone, Copy, Debug, Default)]
pub struct CpuStats {
    pub active: bool,
    pub ticks: u64,
    pub switches: u64,
    pub timer_switches: u64,
    pub yield_switches: u64,
    pub executed_tasks: u64,
    pub runnable: u32,
    pub completed: u32,
    pub timer_interrupts: u64,
    pub reschedule_ipis_received: u64,
    pub reschedule_ipis_sent: u64,
    pub ipi_send_failures: u64,
    pub wakeups: u64,
}

struct KernelTask {
    state: AtomicU8,
    owner_cpu: AtomicU8,
    saved_rsp: UnsafeCell<u64>,
    stack_base: AtomicU64,
    entry: AtomicUsize,
    arg: AtomicUsize,
    wake_at: AtomicU64,
    execution_count: AtomicU64,
}

impl KernelTask {
    const fn empty() -> Self {
        Self {
            state: AtomicU8::new(TASK_FREE),
            owner_cpu: AtomicU8::new(NO_TASK),
            saved_rsp: UnsafeCell::new(0),
            stack_base: AtomicU64::new(0),
            entry: AtomicUsize::new(0),
            arg: AtomicUsize::new(0),
            wake_at: AtomicU64::new(0),
            execution_count: AtomicU64::new(0),
        }
    }
}
unsafe impl Sync for KernelTask {}

struct CpuScheduler {
    active: AtomicBool,
    lock: AtomicBool,
    queue: UnsafeCell<RunQueue>,
    current: AtomicU8,
    idle_rsp: UnsafeCell<u64>,
    retired: UnsafeCell<[u8; MAX_KERNEL_TASKS]>,
    retired_len: UnsafeCell<usize>,
    ticks: AtomicU64,
    quantum_left: AtomicU32,
    switches: AtomicU64,
    timer_switches: AtomicU64,
    yield_switches: AtomicU64,
    executed_tasks: AtomicU64,
    timer_interrupts: AtomicU64,
    reschedule_ipis_received: AtomicU64,
    reschedule_ipis_sent: AtomicU64,
    ipi_send_failures: AtomicU64,
    wakeups: AtomicU64,
    need_reschedule: AtomicBool,
}

impl CpuScheduler {
    const fn new() -> Self {
        Self {
            active: AtomicBool::new(false),
            lock: AtomicBool::new(false),
            queue: UnsafeCell::new(RunQueue::new()),
            current: AtomicU8::new(IDLE_TASK),
            idle_rsp: UnsafeCell::new(0),
            retired: UnsafeCell::new([NO_TASK; MAX_KERNEL_TASKS]),
            retired_len: UnsafeCell::new(0),
            ticks: AtomicU64::new(0),
            quantum_left: AtomicU32::new(CPU_QUANTUM_TICKS),
            switches: AtomicU64::new(0),
            timer_switches: AtomicU64::new(0),
            yield_switches: AtomicU64::new(0),
            executed_tasks: AtomicU64::new(0),
            timer_interrupts: AtomicU64::new(0),
            reschedule_ipis_received: AtomicU64::new(0),
            reschedule_ipis_sent: AtomicU64::new(0),
            ipi_send_failures: AtomicU64::new(0),
            wakeups: AtomicU64::new(0),
            need_reschedule: AtomicBool::new(false),
        }
    }
}
unsafe impl Sync for CpuScheduler {}

static TASKS: [KernelTask; MAX_KERNEL_TASKS] = [const { KernelTask::empty() }; MAX_KERNEL_TASKS];
static CPUS: [CpuScheduler; crate::smp::MAX_CPUS] =
    [const { CpuScheduler::new() }; crate::smp::MAX_CPUS];

#[derive(Clone, Copy)]
enum DispatchReason {
    Requeue,
    Block,
    Exit,
    Idle,
}

unsafe extern "C" {
    fn smp_kernel_context_switch(previous_rsp: *mut u64, next_rsp: u64);
}

core::arch::global_asm!(
    ".global smp_kernel_context_switch",
    "smp_kernel_context_switch:",
    "push rbx",
    "push rbp",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov [rdi], rsp",
    "mov rsp, rsi",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbp",
    "pop rbx",
    "ret",
);

#[inline]
fn read_rflags() -> u64 {
    let flags: u64;
    unsafe {
        core::arch::asm!("pushfq", "pop {}", out(reg) flags, options(nomem, preserves_flags));
    }
    flags
}

#[inline]
fn disable_interrupts() {
    unsafe {
        core::arch::asm!("cli", options(nomem, nostack));
    }
}

#[inline]
fn restore_interrupts(flags: u64) {
    if flags & (1 << 9) != 0 {
        unsafe {
            core::arch::asm!("sti", options(nomem, nostack));
        }
    }
}

fn lock_cpu(cpu_id: usize) -> u64 {
    let cpu = &CPUS[cpu_id];
    let flags = read_rflags();
    disable_interrupts();
    while cpu
        .lock
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    flags
}

fn unlock_cpu(cpu_id: usize, flags: u64) {
    CPUS[cpu_id].lock.store(false, Ordering::Release);
    restore_interrupts(flags);
}

/// Release scheduler state without reopening the local interrupt window.
/// `dispatch` uses this before changing stacks: until the context-switch
/// assembly has installed `next_rsp`, an interrupt would observe `current`
/// for the next task while still executing on the previous task's stack.
#[inline]
fn unlock_cpu_for_switch(cpu_id: usize) {
    CPUS[cpu_id].lock.store(false, Ordering::Release);
}

pub fn set_scheduling_disabled(disabled: bool) {
    SCHEDULING_DISABLED.store(disabled, Ordering::Release);
}

pub fn scheduling_disabled() -> bool {
    SCHEDULING_DISABLED.load(Ordering::Acquire)
}

fn timer_count() -> Option<u32> {
    let hz = crate::vdba::timer::lapic::calibrated_frequency_hz();
    if hz < AP_TIMER_HZ {
        return None;
    }
    let value = hz / AP_TIMER_HZ;
    u32::try_from(value).ok().filter(|count| *count != 0)
}

fn arm_current_cpu_timer() -> bool {
    let Some(count) = timer_count() else {
        return false;
    };
    let Some(base) = crate::smp::lapic_physical_address() else {
        return false;
    };
    unsafe {
        crate::vdba::interrupts::lapic::start_local_kernel_timer(
            base,
            crate::vdba::interrupts::lapic::LAPIC_KERNEL_TIMER_VECTOR,
            count,
        )
    }
}

/// Called after AP-local GDT/TSS/IDT/LAPIC and CPU feature setup. This function
/// never returns; the AP owns its bootstrap stack as its permanent idle context.
pub fn start_ap_cpu(cpu_id: usize) -> ! {
    if cpu_id == 0 || cpu_id >= CPUS.len() {
        loop {
            unsafe {
                core::arch::asm!("cli; hlt", options(nomem, nostack));
            }
        }
    }
    if scheduling_disabled() {
        crate::smp::publish_scheduler_state(cpu_id, crate::smp::STATE_PARKED);
        loop {
            unsafe {
                core::arch::asm!("cli; hlt", options(nomem, nostack));
            }
        }
    }
    if !arm_current_cpu_timer() {
        crate::smp::publish_scheduler_state(cpu_id, crate::smp::STATE_FAILED);
        loop {
            unsafe {
                core::arch::asm!("cli; hlt", options(nomem, nostack));
            }
        }
    }
    let cpu = &CPUS[cpu_id];
    cpu.current.store(IDLE_TASK, Ordering::Release);
    cpu.active.store(true, Ordering::Release);
    crate::smp::publish_scheduler_state(cpu_id, crate::smp::STATE_SCHEDULING);
    // The BSP emits CPU identity and state diagnostics after observing this
    // CPU's atomic acknowledgement. Avoid a multi-call serial record here:
    // COM1 output is shared and the logger is not a line-transaction API.
    unsafe {
        core::arch::asm!("sti", options(nomem, nostack));
    }
    ap_idle_loop()
}

fn ap_idle_loop() -> ! {
    loop {
        // STI followed immediately by HLT closes the idle-check/wakeup window:
        // a pending local timer or reschedule IPI is delivered before sleeping.
        unsafe {
            core::arch::asm!("sti; hlt", options(nomem, nostack));
        }
    }
}

/// BSP-only test scheduler activation. The caller's shell/root stack is adopted
/// as CPU0's idle context and restored after all assigned test tasks finish.
fn activate_boot_cpu() -> bool {
    if !arm_current_cpu_timer() {
        return false;
    }
    let cpu = &CPUS[0];
    cpu.current.store(IDLE_TASK, Ordering::Release);
    cpu.active.store(true, Ordering::Release);
    true
}

fn deactivate_boot_cpu() {
    CPUS[0].active.store(false, Ordering::Release);
    // The test scheduler borrows the BSP's local APIC timer vector. Restore
    // VCL's established timer after all test tasks are reaped.
    if let Some(count) = timer_count() {
        let _ = crate::vdba::interrupts::lapic::start_periodic_timer(
            crate::vdba::timer::lapic::LAPIC_TIMER_VECTOR,
            count,
            16,
        );
    }
}

fn create_task(owner_cpu: usize, entry: extern "C" fn(usize), arg: usize) -> Option<u8> {
    if owner_cpu >= crate::smp::cpu_count() || owner_cpu >= CPUS.len() {
        return None;
    }
    if owner_cpu != 0 && !CPUS[owner_cpu].active.load(Ordering::Acquire) {
        return None;
    }
    let id = TASKS.iter().position(|task| {
        task.state
            .compare_exchange(
                TASK_FREE,
                TASK_PREPARED,
                Ordering::AcqRel,
                Ordering::Relaxed,
            )
            .is_ok()
    })?;
    let Some(stack) = crate::pmm::alloc_pages(TASK_STACK_PAGES) else {
        TASKS[id].state.store(TASK_FREE, Ordering::Release);
        return None;
    };
    let stack_base = stack.as_u64();
    let stack_top = stack_base + (TASK_STACK_PAGES * crate::pmm::PAGE_SIZE) as u64;
    unsafe {
        core::ptr::write_bytes(
            stack_base as *mut u8,
            0,
            TASK_STACK_PAGES * crate::pmm::PAGE_SIZE,
        );
        let top = (stack_top & !15) as *mut u64;
        top.offset(-1).write(task_returned as *const () as u64);
        top.offset(-2)
            .write(kernel_task_trampoline as *const () as u64);
        top.offset(-3).write(0); // r15
        top.offset(-4).write(0); // r14
        top.offset(-5).write(0); // r13
        top.offset(-6).write(id as u64); // r12: stable task identity
        top.offset(-7).write(0); // rbp
        top.offset(-8).write(0); // rbx
        *TASKS[id].saved_rsp.get() = stack_top - 8 * 8;
    }
    TASKS[id]
        .owner_cpu
        .store(owner_cpu as u8, Ordering::Relaxed);
    TASKS[id].stack_base.store(stack_base, Ordering::Relaxed);
    TASKS[id].entry.store(entry as usize, Ordering::Relaxed);
    TASKS[id].arg.store(arg, Ordering::Relaxed);
    TASKS[id].wake_at.store(0, Ordering::Relaxed);
    TASKS[id].execution_count.store(0, Ordering::Relaxed);
    core::sync::atomic::fence(Ordering::Release);
    Some(id as u8)
}

fn discard_prepared_task(task_id: u8) {
    let task = &TASKS[task_id as usize];
    if task
        .state
        .compare_exchange(
            TASK_PREPARED,
            TASK_FREE,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    {
        let base = task.stack_base.swap(0, Ordering::AcqRel);
        if base != 0 {
            let _ = crate::pmm::free_pages(crate::paging::PhysAddr(base), TASK_STACK_PAGES);
        }
    }
}

fn enqueue_task(task_id: u8) -> Result<(), PushError> {
    let task = &TASKS[task_id as usize];
    let owner = task.owner_cpu.load(Ordering::Acquire) as usize;
    let flags = lock_cpu(owner);
    let state = task.state.compare_exchange(
        TASK_PREPARED,
        TASK_RUNNABLE,
        Ordering::AcqRel,
        Ordering::Acquire,
    );
    let result = if state.is_ok() {
        unsafe { (&mut *CPUS[owner].queue.get()).push(task_id) }
    } else {
        Err(PushError::Duplicate)
    };
    if result.is_err() && state.is_ok() {
        task.state.store(TASK_PREPARED, Ordering::Release);
    }
    unlock_cpu(owner, flags);
    result
}

fn notify_cpu(cpu_id: usize) {
    let current = crate::smp::current_logical_id().unwrap_or(usize::MAX);
    if current == cpu_id {
        CPUS[cpu_id].need_reschedule.store(true, Ordering::Release);
        return;
    }
    let Some(apic_id) = crate::smp::apic_id(cpu_id) else {
        CPUS[cpu_id]
            .ipi_send_failures
            .fetch_add(1, Ordering::Relaxed);
        return;
    };
    if crate::vdba::interrupts::lapic::send_reschedule_ipi(apic_id as u8) {
        CPUS[current.min(CPUS.len() - 1)]
            .reschedule_ipis_sent
            .fetch_add(1, Ordering::Relaxed);
    } else {
        CPUS[cpu_id]
            .ipi_send_failures
            .fetch_add(1, Ordering::Relaxed);
    }
}

fn queue_pop_runnable(cpu_id: usize) -> Option<u8> {
    let queue = unsafe { &mut *CPUS[cpu_id].queue.get() };
    while let Some(task_id) = queue.pop() {
        let task = &TASKS[task_id as usize];
        if task
            .state
            .compare_exchange(
                TASK_RUNNABLE,
                TASK_RUNNING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return Some(task_id);
        }
    }
    None
}

fn dispatch(reason: DispatchReason) {
    let Some(cpu_id) = crate::smp::current_logical_id() else {
        return;
    };
    if cpu_id >= CPUS.len() || !CPUS[cpu_id].active.load(Ordering::Acquire) {
        return;
    }
    let cpu = &CPUS[cpu_id];
    let flags = lock_cpu(cpu_id);
    let previous = cpu.current.load(Ordering::Acquire);
    if previous != IDLE_TASK {
        let task = &TASKS[previous as usize];
        match reason {
            DispatchReason::Requeue => {
                if task
                    .state
                    .compare_exchange(
                        TASK_RUNNING,
                        TASK_RUNNABLE,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
                {
                    let result = unsafe { (&mut *cpu.queue.get()).push(previous) };
                    if result.is_err() {
                        task.state.store(TASK_RUNNING, Ordering::Release);
                        unlock_cpu(cpu_id, flags);
                        return;
                    }
                }
            }
            DispatchReason::Block | DispatchReason::Exit | DispatchReason::Idle => {}
        }
    }

    let next = queue_pop_runnable(cpu_id).unwrap_or(IDLE_TASK);
    if next == previous {
        if next != IDLE_TASK {
            TASKS[next as usize]
                .state
                .store(TASK_RUNNING, Ordering::Release);
        }
        cpu.quantum_left.store(CPU_QUANTUM_TICKS, Ordering::Relaxed);
        unlock_cpu(cpu_id, flags);
        return;
    }

    let previous_rsp = if previous == IDLE_TASK {
        cpu.idle_rsp.get()
    } else {
        TASKS[previous as usize].saved_rsp.get()
    };
    let next_rsp = if next == IDLE_TASK {
        unsafe { *cpu.idle_rsp.get() }
    } else {
        TASKS[next as usize]
            .execution_count
            .fetch_add(1, Ordering::Relaxed);
        cpu.executed_tasks.fetch_add(1, Ordering::Relaxed);
        unsafe { *TASKS[next as usize].saved_rsp.get() }
    };
    if next_rsp == 0 {
        if previous != IDLE_TASK {
            TASKS[previous as usize]
                .state
                .store(TASK_RUNNING, Ordering::Release);
        }
        cpu.current.store(previous, Ordering::Release);
        unlock_cpu(cpu_id, flags);
        return;
    }
    cpu.current.store(next, Ordering::Release);
    cpu.quantum_left.store(CPU_QUANTUM_TICKS, Ordering::Relaxed);
    cpu.switches.fetch_add(1, Ordering::Relaxed);
    match reason {
        DispatchReason::Requeue => cpu.yield_switches.fetch_add(1, Ordering::Relaxed),
        DispatchReason::Block | DispatchReason::Exit | DispatchReason::Idle => 0,
    };
    // Keep IF clear across the current-task publication and stack switch.
    // Restoring it here would let a timer interrupt run on `previous_rsp`
    // while scheduler state already names `next`, corrupting both contexts.
    unlock_cpu_for_switch(cpu_id);

    // No scheduler/queue lock crosses this switch. A task's saved stack is
    // private to its owning CPU and the task remains pinned for its lifetime.
    unsafe { smp_kernel_context_switch(previous_rsp, next_rsp) };
    reap_retired(cpu_id);
    restore_interrupts(flags);
}

fn defer_reap(cpu_id: usize, task_id: u8) {
    let cpu = &CPUS[cpu_id];
    unsafe {
        let len = &mut *cpu.retired_len.get();
        if *len < MAX_KERNEL_TASKS {
            (*cpu.retired.get())[*len] = task_id;
            *len += 1;
        }
    }
}

fn reap_retired(cpu_id: usize) {
    let cpu = &CPUS[cpu_id];
    let mut pending = [NO_TASK; MAX_KERNEL_TASKS];
    let count = unsafe {
        let len = &mut *cpu.retired_len.get();
        let count = *len;
        pending[..count].copy_from_slice(&(&*cpu.retired.get())[..count]);
        *len = 0;
        count
    };
    for task_id in pending[..count].iter().copied().filter(|id| *id != NO_TASK) {
        let task = &TASKS[task_id as usize];
        let base = task.stack_base.swap(0, Ordering::AcqRel);
        if base != 0 {
            let _ = crate::pmm::free_pages(crate::paging::PhysAddr(base), TASK_STACK_PAGES);
        }
        task.entry.store(0, Ordering::Relaxed);
        task.arg.store(0, Ordering::Relaxed);
        task.owner_cpu.store(NO_TASK, Ordering::Relaxed);
        task.state.store(TASK_FREE, Ordering::Release);
        WORKER_TEST_REAPED.fetch_add(1, Ordering::Release);
    }
}

extern "C" fn kernel_task_trampoline() -> ! {
    let cpu_id = crate::smp::current_logical_id().expect("worker on undiscovered CPU");
    let task_id = CPUS[cpu_id].current.load(Ordering::Acquire);
    if task_id == IDLE_TASK {
        task_returned()
    }
    reap_retired(cpu_id);
    // A fresh task may be entered from a timer interrupt's saved context,
    // where IF was clear. Publish all task state before allowing preemption.
    unsafe {
        core::arch::asm!("sti", options(nomem, nostack));
    }
    let task = &TASKS[task_id as usize];
    if task.owner_cpu.load(Ordering::Acquire) as usize != cpu_id {
        WORKER_TEST_WRONG_CPU.fetch_add(1, Ordering::Relaxed);
        complete_current_task();
    }
    let entry: extern "C" fn(usize) =
        unsafe { core::mem::transmute(task.entry.load(Ordering::Acquire)) };
    entry(task.arg.load(Ordering::Acquire));
    complete_current_task()
}

extern "C" fn task_returned() -> ! {
    loop {
        unsafe {
            core::arch::asm!("cli; hlt", options(nomem, nostack));
        }
    }
}

fn complete_current_task() -> ! {
    let cpu_id = crate::smp::current_logical_id().expect("task exit without CPU identity");
    let task_id = CPUS[cpu_id].current.load(Ordering::Acquire);
    if task_id != IDLE_TASK {
        TASKS[task_id as usize]
            .state
            .store(TASK_EXITING, Ordering::Release);
        defer_reap(cpu_id, task_id);
    }
    dispatch(DispatchReason::Exit);
    task_returned()
}

/// Called by fixed vector 0x42. The APIC EOI is sent before a context switch.
pub fn on_timer_interrupt() {
    let Some(cpu_id) = crate::smp::current_logical_id() else {
        crate::vdba::interrupts::lapic::send_eoi();
        return;
    };
    if cpu_id >= CPUS.len() {
        crate::vdba::interrupts::lapic::send_eoi();
        return;
    }
    let cpu = &CPUS[cpu_id];
    cpu.timer_interrupts.fetch_add(1, Ordering::Relaxed);
    let ticks = cpu.ticks.fetch_add(1, Ordering::Relaxed) + 1;
    crate::vdba::interrupts::lapic::send_eoi();
    wake_sleepers(cpu_id, ticks);
    if !cpu.active.load(Ordering::Acquire) {
        return;
    }
    if cpu.current.load(Ordering::Acquire) == IDLE_TASK {
        if queue_len(cpu_id) != 0 {
            dispatch(DispatchReason::Idle);
        }
        return;
    }
    let left = cpu.quantum_left.fetch_sub(1, Ordering::Relaxed);
    if left <= 1 && queue_len(cpu_id) != 0 {
        cpu.timer_switches.fetch_add(1, Ordering::Relaxed);
        dispatch(DispatchReason::Requeue);
    } else if left <= 1 {
        cpu.quantum_left.store(CPU_QUANTUM_TICKS, Ordering::Relaxed);
    }
}

/// Called by vector 0x43 after EOI. The destination CPU checks its local queue
/// while interrupts are disabled in the handler, so enqueue-before-IPI is the
/// publication order and there is no lost-wakeup window around HLT.
pub fn on_reschedule_ipi() {
    let Some(cpu_id) = crate::smp::current_logical_id() else {
        crate::vdba::interrupts::lapic::send_eoi();
        return;
    };
    crate::vdba::interrupts::lapic::send_eoi();
    if cpu_id >= CPUS.len() || !CPUS[cpu_id].active.load(Ordering::Acquire) {
        return;
    }
    let cpu = &CPUS[cpu_id];
    cpu.reschedule_ipis_received.fetch_add(1, Ordering::Relaxed);
    cpu.need_reschedule.store(false, Ordering::Release);
    if queue_len(cpu_id) != 0 {
        dispatch(if cpu.current.load(Ordering::Acquire) == IDLE_TASK {
            DispatchReason::Idle
        } else {
            DispatchReason::Requeue
        });
    }
}

fn queue_len(cpu_id: usize) -> usize {
    let flags = lock_cpu(cpu_id);
    let len = unsafe { (&*CPUS[cpu_id].queue.get()).len() };
    unlock_cpu(cpu_id, flags);
    len
}

fn wake_sleepers(cpu_id: usize, ticks: u64) {
    let flags = lock_cpu(cpu_id);
    let cpu = &CPUS[cpu_id];
    for (index, task) in TASKS.iter().enumerate() {
        if task.owner_cpu.load(Ordering::Relaxed) as usize != cpu_id
            || task.wake_at.load(Ordering::Relaxed) > ticks
        {
            continue;
        }
        if task
            .state
            .compare_exchange(
                TASK_BLOCKED,
                TASK_RUNNABLE,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            let pushed = unsafe { (&mut *cpu.queue.get()).push(index as u8).is_ok() };
            if pushed {
                cpu.wakeups.fetch_add(1, Ordering::Relaxed);
            } else {
                task.state.store(TASK_BLOCKED, Ordering::Release);
            }
        }
    }
    unlock_cpu(cpu_id, flags);
}

fn schedule_after_block(deadline: Option<u64>) {
    let Some(cpu_id) = crate::smp::current_logical_id() else {
        return;
    };
    let task_id = CPUS[cpu_id].current.load(Ordering::Acquire);
    if task_id == IDLE_TASK {
        return;
    }
    let flags = lock_cpu(cpu_id);
    let task = &TASKS[task_id as usize];
    task.wake_at
        .store(deadline.unwrap_or(u64::MAX), Ordering::Relaxed);
    task.state.store(TASK_BLOCKED, Ordering::Release);
    unlock_cpu(cpu_id, flags);
    dispatch(DispatchReason::Block);
}

pub fn yield_current() {
    dispatch(DispatchReason::Requeue);
}

pub fn sleep_current(ticks: u64) {
    let Some(cpu_id) = crate::smp::current_logical_id() else {
        return;
    };
    let deadline = CPUS[cpu_id]
        .ticks
        .load(Ordering::Acquire)
        .saturating_add(ticks.max(1));
    schedule_after_block(Some(deadline));
}

pub fn block_current() {
    schedule_after_block(None);
}

pub fn wake_task(task_id: u8) -> bool {
    let Some(task) = TASKS.get(task_id as usize) else {
        return false;
    };
    let owner = task.owner_cpu.load(Ordering::Acquire) as usize;
    if owner >= CPUS.len() {
        return false;
    }
    let flags = lock_cpu(owner);
    let changed = task
        .state
        .compare_exchange(
            TASK_BLOCKED,
            TASK_RUNNABLE,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok();
    let pushed = changed && unsafe { (&mut *CPUS[owner].queue.get()).push(task_id).is_ok() };
    if changed && !pushed {
        task.state.store(TASK_BLOCKED, Ordering::Release);
    }
    if pushed {
        CPUS[owner].wakeups.fetch_add(1, Ordering::Relaxed);
    }
    unlock_cpu(owner, flags);
    if !pushed {
        return false;
    }
    notify_cpu(owner);
    true
}

fn cpu_stats(cpu_id: usize) -> CpuStats {
    if cpu_id >= CPUS.len() {
        return CpuStats::default();
    }
    let cpu = &CPUS[cpu_id];
    CpuStats {
        active: cpu.active.load(Ordering::Acquire),
        ticks: cpu.ticks.load(Ordering::Relaxed),
        switches: cpu.switches.load(Ordering::Relaxed),
        timer_switches: cpu.timer_switches.load(Ordering::Relaxed),
        yield_switches: cpu.yield_switches.load(Ordering::Relaxed),
        executed_tasks: cpu.executed_tasks.load(Ordering::Relaxed),
        runnable: queue_len(cpu_id) as u32,
        completed: WORKER_TEST_REAPED.load(Ordering::Acquire),
        timer_interrupts: cpu.timer_interrupts.load(Ordering::Relaxed),
        reschedule_ipis_received: cpu.reschedule_ipis_received.load(Ordering::Relaxed),
        reschedule_ipis_sent: cpu.reschedule_ipis_sent.load(Ordering::Relaxed),
        ipi_send_failures: cpu.ipi_send_failures.load(Ordering::Relaxed),
        wakeups: cpu.wakeups.load(Ordering::Relaxed),
    }
}

pub fn scheduler_cpu_count() -> usize {
    CPUS.iter()
        .filter(|cpu| cpu.active.load(Ordering::Acquire))
        .count()
}

pub fn stats(cpu_id: usize) -> CpuStats {
    cpu_stats(cpu_id)
}

pub fn parallelism_result() -> (u64, u32, u32, bool, u64, u64) {
    let total = WORKER_TEST_TOTAL.load(Ordering::Acquire) as usize;
    let mut overlap_pairs = 0u32;
    for left in 0..total {
        let left_start = WORKER_TEST_START[left].load(Ordering::Acquire);
        let left_end = WORKER_TEST_END[left].load(Ordering::Acquire);
        if left_start == 0 || left_end == 0 {
            continue;
        }
        for right in left + 1..total {
            if worker_owner(left) == worker_owner(right) {
                continue;
            }
            let right_start = WORKER_TEST_START[right].load(Ordering::Acquire);
            let right_end = WORKER_TEST_END[right].load(Ordering::Acquire);
            if right_start != 0
                && right_end != 0
                && left_start < right_end
                && right_start < left_end
            {
                overlap_pairs += 1;
            }
        }
    }
    (
        overlap_pairs as u64,
        WORKER_TEST_STARTED.load(Ordering::Acquire),
        WORKER_TEST_REAPED.load(Ordering::Acquire),
        WORKER_TEST_WAKE_RESULT.load(Ordering::Acquire),
        WORKER_TEST_SHARED.load(Ordering::Acquire),
        WORKER_TEST_LOCKED.load(Ordering::Acquire),
    )
}

fn worker_owner(worker: usize) -> usize {
    if worker < MAX_TASKS_PER_CPU {
        0
    } else {
        1 + (worker - MAX_TASKS_PER_CPU) / 2
    }
}

fn rdtsc() -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        core::arch::asm!("rdtsc", out("eax") low, out("edx") high, options(nomem, nostack));
    }
    ((high as u64) << 32) | low as u64
}

extern "C" fn validation_worker(index: usize) {
    let Some(cpu_id) = crate::smp::current_logical_id() else {
        return;
    };
    let expected = worker_owner(index);
    if cpu_id != expected {
        WORKER_TEST_WRONG_CPU.fetch_add(1, Ordering::Relaxed);
    }
    if WORKER_TEST_START_COUNT[index].fetch_add(1, Ordering::AcqRel) != 0 {
        WORKER_TEST_DUPLICATES.fetch_add(1, Ordering::Relaxed);
    }
    WORKER_TEST_STARTED.fetch_add(1, Ordering::AcqRel);
    while WORKER_TEST_STARTED.load(Ordering::Acquire) < WORKER_TEST_TOTAL.load(Ordering::Acquire) {
        yield_current();
    }
    // The measured interval begins only after every pinned worker has reached
    // the barrier, so overlap cannot be explained by staggered startup waits.
    WORKER_TEST_START[index].store(rdtsc(), Ordering::Release);

    if index == 0 {
        WORKER_TEST_BLOCKED.store(true, Ordering::Release);
        block_current();
    } else if index == MAX_TASKS_PER_CPU {
        while !WORKER_TEST_BLOCKED.load(Ordering::Acquire) {
            yield_current();
        }
        let target = WORKER_TEST_WAKE_TARGET.load(Ordering::Acquire);
        // The flag precedes the BLOCKED transition. Retry so an early wake
        // cannot be lost in that small publication window.
        for _ in 0..100_000 {
            if wake_task(target) {
                WORKER_TEST_WAKE_RESULT.store(true, Ordering::Release);
                break;
            }
            yield_current();
        }
    }

    // Bounded CPU-bound phase; LAPIC timer ticks must rotate local runnable tasks.
    let mut accumulator = index as u64;
    for iteration in 0..3_000_000u32 {
        accumulator = accumulator
            .wrapping_mul(6364136223846793005)
            .wrapping_add(iteration as u64 + 1);
        if iteration & 0x3ff == 0 {
            WORKER_TEST_SHARED.fetch_add(1, Ordering::Relaxed);
        }
    }
    core::hint::black_box(accumulator);

    // Stress the cooperative yield path and a kernel-only lock-protected object.
    for _ in 0..32 {
        // This lock is shared by tasks on every CPU. Disable local interrupts
        // while acquiring/holding it so a timer cannot preempt its owner and
        // schedule a same-CPU waiter that would spin forever on the lock.
        let flags = read_rflags();
        disable_interrupts();
        while WORKER_TEST_LOCK
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        WORKER_TEST_LOCKED.fetch_add(1, Ordering::Relaxed);
        WORKER_TEST_LOCK.store(false, Ordering::Release);
        restore_interrupts(flags);
        yield_current();
    }
    WORKER_TEST_END[index].store(rdtsc(), Ordering::Release);
}

/// Bounded deterministic kernel-only test. CPU0 adopts the calling shell stack
/// as idle; other CPUs run only statically defined workers and the private
/// scheduler. No worker allocates or calls a device/filesystem/process service.
pub fn run_validation() -> Result<(), &'static str> {
    if WORKER_TEST_ACTIVE.swap(true, Ordering::AcqRel) {
        return Err("test already active");
    }
    let online = crate::smp::cpu_count();
    if online < 2 || scheduling_disabled() {
        WORKER_TEST_ACTIVE.store(false, Ordering::Release);
        return Err("requires enabled AP scheduler");
    }
    let cpu_total = online.min(crate::smp::MAX_CPUS);
    let ap_count = cpu_total - 1;
    let total = MAX_TASKS_PER_CPU + ap_count * 2;
    if total > WORKER_TEST_START.len() {
        WORKER_TEST_ACTIVE.store(false, Ordering::Release);
        return Err("worker test capacity");
    }
    WORKER_TEST_TOTAL.store(total as u32, Ordering::Release);
    WORKER_TEST_STARTED.store(0, Ordering::Release);
    WORKER_TEST_REAPED.store(0, Ordering::Release);
    WORKER_TEST_DUPLICATES.store(0, Ordering::Release);
    WORKER_TEST_WRONG_CPU.store(0, Ordering::Release);
    WORKER_TEST_SHARED.store(0, Ordering::Release);
    WORKER_TEST_LOCKED.store(0, Ordering::Release);
    WORKER_TEST_TIMER_SWITCHES.store(
        CPUS.iter()
            .map(|cpu| cpu.timer_switches.load(Ordering::Relaxed))
            .sum(),
        Ordering::Release,
    );
    WORKER_TEST_BLOCKED.store(false, Ordering::Release);
    WORKER_TEST_WAKE_RESULT.store(false, Ordering::Release);
    WORKER_TEST_WAKE_TARGET.store(NO_TASK, Ordering::Release);
    for slot in WORKER_TEST_START.iter().chain(WORKER_TEST_END.iter()) {
        slot.store(0, Ordering::Relaxed);
    }
    for slot in &WORKER_TEST_START_COUNT {
        slot.store(0, Ordering::Relaxed);
    }

    let mut task_ids = [NO_TASK; MAX_TASKS_PER_CPU * 2];
    for index in 0..total {
        let owner = if index < MAX_TASKS_PER_CPU {
            0
        } else {
            1 + (index - MAX_TASKS_PER_CPU) / 2
        };
        let Some(id) = create_task(owner, validation_worker, index) else {
            for id in task_ids.iter().copied().filter(|id| *id != NO_TASK) {
                discard_prepared_task(id);
            }
            WORKER_TEST_ACTIVE.store(false, Ordering::Release);
            return Err("kernel worker allocation failed");
        };
        task_ids[index] = id;
    }
    WORKER_TEST_WAKE_TARGET.store(task_ids[0], Ordering::Release);

    let mut accepted = 0usize;
    for index in 0..MAX_TASKS_PER_CPU {
        if enqueue_task(task_ids[index]).is_err() {
            for id in task_ids.iter().copied().filter(|id| *id != NO_TASK) {
                discard_prepared_task(id);
            }
            WORKER_TEST_ACTIVE.store(false, Ordering::Release);
            return Err("BSP run queue unexpectedly full");
        }
        accepted += 1;
    }
    // A separate prepared task proves a full run queue rejects cleanly. Its
    // stack is reclaimed before workers are dispatched.
    if let Some(id) = create_task(0, validation_worker, total) {
        match enqueue_task(id) {
            Err(PushError::Full) => {
                discard_prepared_task(id);
            }
            _ => {
                for id in task_ids.iter().copied().filter(|id| *id != NO_TASK) {
                    discard_prepared_task(id);
                }
                WORKER_TEST_ACTIVE.store(false, Ordering::Release);
                return Err("run queue exhaustion invariant failed");
            }
        }
    } else {
        for id in task_ids.iter().copied().filter(|id| *id != NO_TASK) {
            discard_prepared_task(id);
        }
        WORKER_TEST_ACTIVE.store(false, Ordering::Release);
        return Err("queue exhaustion probe allocation failed");
    }
    for index in MAX_TASKS_PER_CPU..total {
        if enqueue_task(task_ids[index]).is_err() {
            WORKER_TEST_ACTIVE.store(false, Ordering::Release);
            return Err("AP run queue enqueue failed");
        }
        accepted += 1;
    }
    if accepted != total || !activate_boot_cpu() {
        WORKER_TEST_ACTIVE.store(false, Ordering::Release);
        return Err("BSP scheduler activation failed");
    }
    for cpu_id in 1..cpu_total {
        notify_cpu(cpu_id);
    }
    dispatch(DispatchReason::Idle);

    let deadline = rdtsc().wrapping_add(crate::vdba::timer::tsc_frequency_hz().saturating_mul(20));
    while WORKER_TEST_REAPED.load(Ordering::Acquire) < total as u32 {
        if rdtsc().wrapping_sub(deadline) < (1u64 << 63) {
            // Quarantine a timed-out run: leave live worker state and stacks
            // intact instead of returning and making a retry reuse them.
            return Err("worker completion timeout");
        }
        unsafe {
            core::arch::asm!("sti; hlt", options(nomem, nostack));
        }
    }
    deactivate_boot_cpu();
    WORKER_TEST_ACTIVE.store(false, Ordering::Release);
    let (overlap, started, reaped, woke, shared, locked) = parallelism_result();
    if started != total as u32 || reaped != total as u32 {
        return Err("worker lifecycle mismatch");
    }
    if WORKER_TEST_DUPLICATES.load(Ordering::Acquire) != 0
        || WORKER_TEST_WRONG_CPU.load(Ordering::Acquire) != 0
        || WORKER_TEST_START_COUNT[..total]
            .iter()
            .any(|count| count.load(Ordering::Acquire) != 1)
    {
        return Err("duplicate execution or CPU affinity violation");
    }
    let timer_switches: u64 = CPUS
        .iter()
        .map(|cpu| cpu.timer_switches.load(Ordering::Relaxed))
        .sum();
    let timer_preemptions =
        timer_switches.saturating_sub(WORKER_TEST_TIMER_SWITCHES.load(Ordering::Acquire));
    if overlap == 0
        || !woke
        || shared == 0
        || locked < (total * 32) as u64
        || timer_preemptions == 0
    {
        return Err("parallelism, wakeup, atomic or lock invariant failed");
    }
    Ok(())
}

pub fn worker_test_results() -> (u32, u32, u64, u64, bool, u32) {
    let (overlap, started, reaped, woke, shared, locked) = parallelism_result();
    (started, reaped as u32, overlap, shared, woke, locked as u32)
}

pub fn timer_enabled() -> bool {
    AP_TIMER_INITIALIZED.load(Ordering::Acquire)
}

pub fn set_timer_enabled() {
    AP_TIMER_INITIALIZED.store(true, Ordering::Release);
}

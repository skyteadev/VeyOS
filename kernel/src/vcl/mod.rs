//! VCL - VeyOS Compatibility Layer & Process Management Architecture.
//!
//! Provides cross-platform ABI adapters, unified syscall dispatching,
//! process/thread management, preemptive scheduling, address space isolation,
//! memory validation, binary loaders, and Ring 3 usermode execution.

pub mod abi;
pub mod arch;
pub mod compat;
mod compat_tests;
pub mod cpu_local;
pub mod dispatch;
pub mod error;
pub mod exec;
pub mod fs;
pub mod io;
pub mod ipc;
pub mod loader;
pub mod memory;
pub mod package;
pub mod process;
mod runtime_tests;
pub mod scheduler;
pub mod syscall;
pub mod tests;
pub mod thread;
pub mod time;

pub use abi::{AbiTarget, SyscallArgs, SyscallNumber};
pub use arch::x86_64::init_syscall_entry;
pub use compat::linux::map_linux_syscall;
pub use dispatch::dispatch_syscall;
pub use error::{VclError, VclResult};
pub use exec::{
    create_test_elf_binary, exec_elf, run_usermode_test, spawn_from_vfs, spawn_process,
};
pub use io::{ConsoleKind, FdTable, FileDescriptor, VclStat};
pub use ipc::WaitQueue;
pub use loader::{ElfLoader, ExecutableLoader, LoadedElf, PeLoader};
pub use memory::{
    copy_from_user, copy_to_user, validate_user_ptr, validate_user_range, validate_user_str,
    KernelStack, ProcessAddressSpace, UserPtr, UserSlice, UserStack, VmaRegion,
};
pub use package::{detect_format, PackageFormat, PackageMetadata};
pub use process::{
    allocate_pid, create_initial_process, create_process, exit_process, for_each_process,
    get_current_pid, with_current_process_mut, with_process, with_process_mut, ProcessId,
    ProcessState,
};
pub use scheduler::{
    block_current, enqueue, exit_current, on_timer_tick, schedule, sleep_current, wake_thread,
    yield_current,
};
pub use thread::{
    allocate_tid, create_thread, get_current_tid, set_thread_state, terminate_thread, with_thread,
    with_thread_mut, CpuContext, ThreadId, ThreadState,
};
pub use time::{clock_gettime, nanosleep, ClockId, Timespec};

static mut VCL_INITIALIZED: bool = false;

/// Returns true if VCL subsystem has completed initialization.
pub fn is_initialized() -> bool {
    unsafe { VCL_INITIALIZED }
}

/// Initialize the VeyOS Compatibility Layer & Process subsystem and run self-tests & usermode test.
pub fn init(bootstrap_stack_top: u64) {
    crate::serial_write(b"[VCL] Initializing Vey Compatibility Layer & Process Manager...\r\n");

    // 1. Initialize x86_64 MSRs (STAR, LSTAR, SFMASK, EFER.SCE)
    memory::protection::init();
    arch::x86_64::runtime::init();
    init_syscall_entry();

    // 2. Initialize process table and spawn root init process
    let _ = create_initial_process();
    crate::serial_write(b"[VCL] User address-space manager initialized\r\n");
    crate::serial_write(b"[VCL] ELF loader initialized\r\n");

    // 3. Initialize Preemptive Scheduler
    scheduler::init(bootstrap_stack_top);

    // 4. Run VCL unit self-tests
    tests::run_all_tests();
    runtime_tests::run(bootstrap_stack_top);

    // 5. Run Ring 3 usermode integration test & process spawner
    run_usermode_test();
    compat_tests::run();

    unsafe {
        VCL_INITIALIZED = true;
    }

    crate::serial_write(b"[VCL] Ready\r\n");
}

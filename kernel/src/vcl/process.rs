//! VCL Process abstraction, PID allocation, and process table.

use crate::heap::IrqSpinlock;
use crate::vcl::error::{VclError, VclResult};
use crate::vcl::io::FdTable;
use crate::vcl::memory::address_space::ProcessAddressSpace;
use crate::vcl::thread::{terminate_process_threads, ThreadId};
use crate::vfs::Credentials;
use core::sync::atomic::{AtomicU64, Ordering};

pub const MAX_PROCESSES: usize = 16;
pub const MAX_NAME_LEN: usize = 32;
pub const MAX_PATH_LEN: usize = 128;
pub const MAX_THREADS_PER_PROCESS: usize = 4;

/// Strongly-typed Process Identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct ProcessId(pub u64);

impl ProcessId {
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

/// Operational state of a process in VeyOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessState {
    Created,
    Ready,
    Running,
    Blocked,
    Zombie,
    Terminated,
}

/// Process Control Block (PCB) representation.
pub struct Process {
    pub pid: ProcessId,
    pub abi: crate::vcl::abi::AbiTarget,
    pub ppid: Option<ProcessId>,
    pub state: ProcessState,
    pub exit_code: i32,
    pub exit_signal: i32,
    pub wait_tid: Option<ThreadId>,
    pub fd_table: FdTable,
    pub credentials: Credentials,
    pub cwd: [u8; MAX_PATH_LEN],
    pub cwd_len: usize,
    pub heap_brk: u64,
    pub name: [u8; MAX_NAME_LEN],
    pub name_len: usize,
    pub address_space: Option<ProcessAddressSpace>,
    pub threads: [Option<ThreadId>; MAX_THREADS_PER_PROCESS],
    pub used: bool,
}

impl Process {
    pub const fn empty() -> Self {
        Self {
            pid: ProcessId(0),
            abi: crate::vcl::abi::AbiTarget::Linux,
            ppid: None,
            state: ProcessState::Terminated,
            exit_code: 0,
            exit_signal: 0,
            wait_tid: None,
            fd_table: FdTable::new(),
            credentials: Credentials::ROOT,
            cwd: [0; MAX_PATH_LEN],
            cwd_len: 0,
            heap_brk: 0x0000_0000_1000_0000,
            name: [0; MAX_NAME_LEN],
            name_len: 0,
            address_space: None,
            threads: [None; MAX_THREADS_PER_PROCESS],
            used: false,
        }
    }

    pub fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("<unknown>")
    }

    pub fn cwd_str(&self) -> &str {
        core::str::from_utf8(&self.cwd[..self.cwd_len]).unwrap_or("/")
    }

    pub fn add_thread(&mut self, tid: ThreadId) -> VclResult<()> {
        for slot in self.threads.iter_mut() {
            if slot.is_none() {
                *slot = Some(tid);
                return Ok(());
            }
        }
        Err(VclError::TooManyOpenFiles)
    }

    pub fn remove_thread(&mut self, tid: ThreadId) {
        for slot in self.threads.iter_mut() {
            if *slot == Some(tid) {
                *slot = None;
            }
        }
    }
}

static PROCESS_LOCK: IrqSpinlock = IrqSpinlock::new();
static mut PROCESS_TABLE: [Process; MAX_PROCESSES] = [
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
    Process::empty(),
];

static NEXT_PID: AtomicU64 = AtomicU64::new(2);

/// Allocate the next available ProcessId without reuse collision.
pub fn allocate_pid() -> ProcessId {
    ProcessId::new(NEXT_PID.fetch_add(1, Ordering::Relaxed))
}

/// Return the ProcessId of the currently active execution context.
pub fn get_current_pid() -> ProcessId {
    ProcessId::new(crate::vcl::cpu_local::current().pid())
}

/// Set current active PID.
pub fn set_current_pid(pid: ProcessId) {
    crate::vcl::cpu_local::current().set_pid(pid.as_u64());
}

/// Create and register the root/init process (PID 1).
pub fn create_initial_process() -> VclResult<ProcessId> {
    let rflags = PROCESS_LOCK.lock();

    unsafe {
        let slot = &mut PROCESS_TABLE[0];
        slot.used = true;
        slot.pid = ProcessId::new(1);
        slot.ppid = None;
        slot.state = ProcessState::Running;
        slot.exit_code = 0;
        slot.exit_signal = 0;
        slot.wait_tid = None;
        slot.fd_table = FdTable::new();
        slot.credentials = Credentials::ROOT;
        slot.cwd[0] = b'/';
        slot.cwd_len = 1;
        slot.heap_brk = 0x0000_0000_1000_0000;
        let name = b"shell";
        slot.name[..name.len()].copy_from_slice(name);
        slot.name_len = name.len();
        slot.address_space = None;
        slot.threads = [None; MAX_THREADS_PER_PROCESS];
    }

    crate::vcl::cpu_local::current().set_pid(1);
    PROCESS_LOCK.unlock(rflags);
    Ok(ProcessId::new(1))
}

/// Spawn or register a new process in the process table.
pub fn create_process(name: &str, ppid: Option<ProcessId>) -> VclResult<ProcessId> {
    let pid = allocate_pid();
    let rflags = PROCESS_LOCK.lock();

    unsafe {
        // Capture parent resources under the same IRQ-safe table lock.
        let inherited = if let Some(parent) = ppid {
            let Some(parent) = PROCESS_TABLE
                .iter()
                .find(|p| p.used && p.pid == parent && p.state != ProcessState::Zombie)
            else {
                PROCESS_LOCK.unlock(rflags);
                return Err(VclError::ProcessNotFound);
            };
            match parent.fd_table.inherit() {
                Ok(fds) => Some((fds, parent.credentials, parent.cwd, parent.cwd_len)),
                Err(e) => {
                    PROCESS_LOCK.unlock(rflags);
                    return Err(e);
                }
            }
        } else {
            None
        };
        let Some(slot) = PROCESS_TABLE.iter_mut().find(|p| !p.used) else {
            if let Some((mut fds, _, _, _)) = inherited {
                fds.close_all();
            }
            PROCESS_LOCK.unlock(rflags);
            return Err(VclError::OutOfMemory);
        };
        {
            slot.used = true;
            slot.pid = pid;
            slot.abi = crate::vcl::abi::AbiTarget::Linux;
            slot.ppid = ppid;
            slot.state = ProcessState::Created;
            slot.exit_code = 0;
            slot.exit_signal = 0;
            slot.wait_tid = None;
            if let Some((fds, creds, cwd, len)) = inherited {
                slot.fd_table = fds;
                slot.credentials = creds;
                slot.cwd = cwd;
                slot.cwd_len = len;
            } else {
                slot.fd_table = FdTable::new();
                slot.credentials = Credentials::ROOT;
                slot.cwd[0] = b'/';
                slot.cwd_len = 1;
            }
            slot.heap_brk = 0x0000_0000_1000_0000;
            slot.address_space = None;
            slot.threads = [None; MAX_THREADS_PER_PROCESS];

            let bytes = name.as_bytes();
            let len = bytes.len().min(MAX_NAME_LEN);
            slot.name[..len].copy_from_slice(&bytes[..len]);
            slot.name_len = len;

            PROCESS_LOCK.unlock(rflags);
            return Ok(pid);
        }
    }
}

/// Mark a process as terminated with an exit code, transitioning to Zombie.
pub fn exit_process(pid: ProcessId, exit_code: i32) -> VclResult<()> {
    if pid == ProcessId::new(1) {
        return Err(VclError::PermissionDenied);
    }
    let rflags = PROCESS_LOCK.lock();
    let result = unsafe {
        if let Some(index) = PROCESS_TABLE.iter().position(|p| p.used && p.pid == pid) {
            let parent = PROCESS_TABLE[index].ppid;
            let slot = &mut PROCESS_TABLE[index];
            if slot.state == ProcessState::Zombie {
                PROCESS_LOCK.unlock(rflags);
                return Err(VclError::ProcessNotFound);
            }
            slot.state = ProcessState::Zombie;
            slot.exit_code = exit_code;
            slot.wait_tid = None;
            slot.fd_table.close_all();
            terminate_process_threads(pid);
            // PID 1 adopts all children, including already dead ones.
            for child in PROCESS_TABLE.iter_mut() {
                if child.used && child.ppid == Some(pid) {
                    child.ppid = Some(ProcessId(1));
                }
            }
            let wake = PROCESS_TABLE
                .iter_mut()
                .find(|p| p.used && Some(p.pid) == parent)
                .and_then(|p| p.wait_tid.take());
            Ok(wake)
        } else {
            Err(VclError::ProcessNotFound)
        }
    };
    PROCESS_LOCK.unlock(rflags);
    match result {
        Ok(wake) => {
            if let Some(tid) = wake {
                crate::vcl::scheduler::wake_thread(tid);
            }
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// Free off-stack resources while retaining statuses for living user parents.
/// PID 1 is the shell/init and automatically reaps its uncollected children.
pub fn reap_zombies() {
    crate::vcl::thread::reap_dead_threads();
    let rflags = PROCESS_LOCK.lock();
    unsafe {
        for slot in PROCESS_TABLE.iter_mut() {
            if slot.used && slot.state == ProcessState::Zombie && slot.pid != get_current_pid() {
                slot.address_space = None;
                slot.threads = [None; MAX_THREADS_PER_PROCESS];
                if slot.ppid.is_none() || slot.ppid == Some(ProcessId(1)) {
                    slot.state = ProcessState::Terminated;
                    slot.used = false;
                }
            }
        }
    }
    PROCESS_LOCK.unlock(rflags);
}

/// Construction failure is not a waitable child exit. The image never ran.
pub(crate) fn abort_creation(pid: ProcessId) {
    let _ = exit_process(pid, -1);
    let _ = with_process_mut(pid, |p| {
        p.address_space = None;
        p.used = false;
    });
    crate::vcl::thread::reap_dead_threads();
}

/// wait4 subset: a specific child or any child, optional WNOHANG. Single
/// userspace thread per process; no signals, process groups, or rusage yet.
pub fn wait_child(wanted: i32, status: Option<usize>, nonblocking: bool) -> VclResult<u64> {
    let parent = get_current_pid();
    loop {
        crate::vcl::thread::reap_dead_threads();
        let flags = PROCESS_LOCK.lock();
        let result = unsafe {
            let found = PROCESS_TABLE.iter().position(|p| {
                p.used
                    && p.ppid == Some(parent)
                    && (wanted == -1 || p.pid.0 == wanted as u64)
                    && p.state == ProcessState::Zombie
            });
            if let Some(index) = found {
                let child = &PROCESS_TABLE[index];
                let value = if child.exit_signal != 0 {
                    child.exit_signal
                } else {
                    (child.exit_code & 255) << 8
                };
                let pid = child.pid.0;
                // Copy and consume under one lock: EFAULT cannot lose the status.
                let copied = if let Some(addr) = status {
                    let proc = PROCESS_TABLE
                        .iter()
                        .find(|p| p.used && p.pid == parent)
                        .unwrap();
                    match proc.address_space.as_ref() {
                        Some(a) => a.copy_bytes(addr, &value as *const i32 as *mut u8, 4, true),
                        None => Err(VclError::BadAddress),
                    }
                } else {
                    Ok(())
                };
                copied.map(|_| {
                    let child = &mut PROCESS_TABLE[index];
                    child.address_space = None;
                    child.threads = [None; MAX_THREADS_PER_PROCESS];
                    child.used = false;
                    child.state = ProcessState::Terminated;
                    Some(pid)
                })
            } else if !PROCESS_TABLE.iter().any(|p| {
                p.used && p.ppid == Some(parent) && (wanted == -1 || p.pid.0 == wanted as u64)
            }) {
                Err(VclError::NoChild)
            } else if nonblocking {
                Ok(Some(0))
            } else {
                let tid = crate::vcl::thread::get_current_tid();
                let proc = PROCESS_TABLE
                    .iter_mut()
                    .find(|p| p.used && p.pid == parent)
                    .unwrap();
                proc.wait_tid = Some(tid);
                crate::vcl::thread::with_thread_mut(tid, |t| {
                    t.wake_tick = 0;
                    t.state = crate::vcl::thread::ThreadState::Blocked;
                })
                .unwrap();
                Ok(None)
            }
        };
        match result {
            Ok(None) => {
                // Keep IF clear between waiter registration and switching away.
                PROCESS_LOCK.unlock(0);
                crate::vcl::scheduler::schedule();
                if flags & 512 != 0 {
                    unsafe {
                        core::arch::asm!("sti", options(nomem, nostack));
                    }
                }
            }
            other => {
                PROCESS_LOCK.unlock(flags);
                return other.map(|n| n.unwrap());
            }
        }
    }
}

/// Execute a closure with mutable access to a process's control block.
pub fn with_process_mut<R>(pid: ProcessId, f: impl FnOnce(&mut Process) -> R) -> VclResult<R> {
    let rflags = PROCESS_LOCK.lock();

    let result = unsafe {
        PROCESS_TABLE
            .iter_mut()
            .find(|s| s.used && s.pid == pid)
            .map(f)
    };

    PROCESS_LOCK.unlock(rflags);
    result.ok_or(VclError::ProcessNotFound)
}

/// Execute a closure with read access to a process's control block.
pub fn with_process<R>(pid: ProcessId, f: impl FnOnce(&Process) -> R) -> VclResult<R> {
    let rflags = PROCESS_LOCK.lock();

    let result = unsafe { PROCESS_TABLE.iter().find(|s| s.used && s.pid == pid).map(f) };

    PROCESS_LOCK.unlock(rflags);
    result.ok_or(VclError::ProcessNotFound)
}

/// Execute a closure with read access to the currently active process's control block.
pub fn with_current_process_mut<R>(f: impl FnOnce(&mut Process) -> R) -> VclResult<R> {
    let cur = get_current_pid();
    with_process_mut(cur, f)
}

/// Iterate over all active processes (used for `ps` command).
pub fn for_each_process<F: FnMut(&Process)>(mut f: F) {
    let rflags = PROCESS_LOCK.lock();
    unsafe {
        for proc in PROCESS_TABLE.iter() {
            if proc.used {
                f(proc);
            }
        }
    }
    PROCESS_LOCK.unlock(rflags);
}

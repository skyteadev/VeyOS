//! WaitQueue IPC primitive for thread synchronization, blocking, and waking.

use crate::heap::IrqSpinlock;
use crate::vcl::thread::ThreadId;

pub const MAX_WAITERS: usize = 16;

/// WaitQueue enabling threads to sleep until awakened by another thread or interrupt.
pub struct WaitQueue {
    lock: IrqSpinlock,
    waiters: [Option<ThreadId>; MAX_WAITERS],
}

impl Default for WaitQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl WaitQueue {
    pub const fn new() -> Self {
        Self {
            lock: IrqSpinlock::new(),
            waiters: [None; MAX_WAITERS],
        }
    }

    /// Add a thread to this wait queue.
    pub fn add_waiter(&mut self, tid: ThreadId) -> bool {
        let rflags = self.lock.lock();
        if self.waiters.contains(&Some(tid)) {
            self.lock.unlock(rflags);
            return true;
        }
        for slot in self.waiters.iter_mut() {
            if slot.is_none() {
                *slot = Some(tid);
                self.lock.unlock(rflags);
                return true;
            }
        }
        self.lock.unlock(rflags);
        false
    }

    /// Wake one waiting thread from this queue and return its ThreadId.
    pub fn wake_one(&mut self) -> Option<ThreadId> {
        let rflags = self.lock.lock();
        for slot in self.waiters.iter_mut() {
            if let Some(tid) = slot.take() {
                self.lock.unlock(rflags);
                return Some(tid);
            }
        }
        self.lock.unlock(rflags);
        None
    }

    /// Wake all waiting threads from this queue and pass their ThreadIds to `f`.
    pub fn wake_all<F: FnMut(ThreadId)>(&mut self, mut f: F) {
        let rflags = self.lock.lock();
        let ready = core::mem::replace(&mut self.waiters, [None; MAX_WAITERS]);
        self.lock.unlock(rflags);
        for tid in ready.into_iter().flatten() {
            f(tid);
        }
    }
}

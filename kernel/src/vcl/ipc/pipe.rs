//! Bounded anonymous byte pipes. Endpoint references own slots; BSP IRQ masking
//! makes checking the condition, registering a waiter and blocking atomic.
use crate::heap::IrqSpinlock;
use crate::vcl::{
    error::{VclError as E, VclResult},
    scheduler,
    thread::{self, ThreadId, ThreadState},
};
const SLOTS: usize = 8;
const CAPACITY: usize = 512;
struct Pipe {
    id: u64,
    readers: u32,
    writers: u32,
    bytes: [u8; CAPACITY],
    head: usize,
    len: usize,
    waits: [Option<ThreadId>; 16],
}
impl Pipe {
    const fn empty() -> Self {
        Self {
            id: 0,
            readers: 0,
            writers: 0,
            bytes: [0; CAPACITY],
            head: 0,
            len: 0,
            waits: [None; 16],
        }
    }
}
static LOCK: IrqSpinlock = IrqSpinlock::new();
static mut PIPES: [Pipe; SLOTS] = [const { Pipe::empty() }; SLOTS];
static NEXT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);
pub fn create() -> VclResult<u64> {
    let flags = LOCK.lock();
    let result = unsafe {
        PIPES
            .iter_mut()
            .find(|p| p.readers == 0 && p.writers == 0)
            .map(|p| {
                *p = Pipe::empty();
                p.id = NEXT.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                p.readers = 1;
                p.writers = 1;
                p.id
            })
            .ok_or(E::TooManyOpenFiles)
    };
    LOCK.unlock(flags);
    result
}
pub fn retain(id: u64, write: bool) -> VclResult<()> {
    let flags = LOCK.lock();
    let result = unsafe {
        PIPES
            .iter_mut()
            .find(|p| p.id == id && (p.readers != 0 || p.writers != 0))
            .ok_or(E::BadFileDescriptor)
            .and_then(|p| {
                let refs = if write {
                    &mut p.writers
                } else {
                    &mut p.readers
                };
                if *refs == 0 {
                    return Err(E::BadFileDescriptor);
                }
                *refs = refs.checked_add(1).ok_or(E::TooManyOpenFiles)?;
                Ok(())
            })
    };
    LOCK.unlock(flags);
    result
}
fn wake(waits: [Option<ThreadId>; 16]) {
    for tid in waits.into_iter().flatten() {
        scheduler::wake_thread(tid);
    }
}
pub fn release(id: u64, write: bool) {
    let flags = LOCK.lock();
    let waits = unsafe {
        PIPES
            .iter_mut()
            .find(|p| p.id == id)
            .map(|p| {
                let refs = if write {
                    &mut p.writers
                } else {
                    &mut p.readers
                };
                assert!(*refs != 0, "pipe reference ownership");
                *refs -= 1;
                core::mem::replace(&mut p.waits, [None; 16])
            })
            .unwrap_or([None; 16])
    };
    LOCK.unlock(flags);
    wake(waits);
}
fn transfer(id: u64, write: bool, buf: *mut u8, len: usize) -> VclResult<usize> {
    if len == 0 {
        return Ok(0);
    }
    loop {
        let flags = LOCK.lock();
        let result = unsafe {
            PIPES
                .iter_mut()
                .find(|p| p.id == id && (p.readers != 0 || p.writers != 0))
                .ok_or(E::BadFileDescriptor)
                .and_then(|p| {
                    if write && p.readers == 0 {
                        return Err(E::PipeClosed);
                    }
                    if !write && p.len == 0 && p.writers == 0 {
                        return Ok(Some((0, [None; 16])));
                    }
                    let available = if write { CAPACITY - p.len } else { p.len };
                    if available != 0 {
                        let n = len.min(available);
                        for i in 0..n {
                            if write {
                                p.bytes[(p.head + p.len + i) % CAPACITY] = *buf.add(i);
                            } else {
                                *buf.add(i) = p.bytes[(p.head + i) % CAPACITY];
                            }
                        }
                        if write {
                            p.len += n;
                        } else {
                            p.head = (p.head + n) % CAPACITY;
                            p.len -= n;
                        }
                        return Ok(Some((n, core::mem::replace(&mut p.waits, [None; 16]))));
                    }
                    let tid = thread::get_current_tid();
                    let slot = p
                        .waits
                        .iter_mut()
                        .find(|s| s.is_none())
                        .ok_or(E::ResourceBusy)?;
                    thread::with_thread_mut(tid, |t| {
                        t.wake_tick = 0;
                        t.state = ThreadState::Blocked;
                    })?;
                    *slot = Some(tid);
                    Ok(None)
                })
        };
        match result {
            Ok(None) => {
                LOCK.unlock(0);
                scheduler::schedule();
                if flags & 512 != 0 {
                    unsafe {
                        core::arch::asm!("sti", options(nomem, nostack));
                    }
                }
            }
            Ok(Some((n, waits))) => {
                LOCK.unlock(flags);
                wake(waits);
                return Ok(n);
            }
            Err(e) => {
                LOCK.unlock(flags);
                return Err(e);
            }
        }
    }
}
pub fn read(id: u64, buf: &mut [u8]) -> VclResult<usize> {
    transfer(id, false, buf.as_mut_ptr(), buf.len())
}
pub fn write(id: u64, buf: &[u8]) -> VclResult<usize> {
    transfer(id, true, buf.as_ptr() as *mut u8, buf.len())
}

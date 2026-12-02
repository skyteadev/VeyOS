#[path = "../kernel/src/smp/scheduler/queue.rs"]
mod queue;

use queue::{PushError, RunQueue};

#[test]
fn queue_is_fifo_and_empty_pop_is_none() {
    let mut q = RunQueue::new();
    assert_eq!(q.pop(), None);
    q.push(3).unwrap();
    q.push(1).unwrap();
    assert_eq!(q.pop(), Some(3));
    assert_eq!(q.pop(), Some(1));
    assert_eq!(q.pop(), None);
}

#[test]
fn queue_rejects_duplicate_entries() {
    let mut q = RunQueue::new();
    q.push(7).unwrap();
    assert_eq!(q.push(7), Err(PushError::Duplicate));
    assert_eq!(q.len(), 1);
    assert_eq!(q.pop(), Some(7));
}

#[test]
fn queue_reports_full_without_corrupting_fifo_order() {
    let mut q = RunQueue::new();
    for id in 0..queue::RUN_QUEUE_CAPACITY as u8 {
        q.push(id).unwrap();
    }
    assert_eq!(q.push(99), Err(PushError::Full));
    for id in 0..queue::RUN_QUEUE_CAPACITY as u8 {
        assert_eq!(q.pop(), Some(id));
    }
    assert_eq!(q.pop(), None);
}

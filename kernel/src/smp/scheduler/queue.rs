//! Fixed-capacity FIFO used by one CPU's pinned kernel-task scheduler.

pub const RUN_QUEUE_CAPACITY: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushError {
    Full,
    Duplicate,
}

pub struct RunQueue {
    entries: [u8; RUN_QUEUE_CAPACITY],
    head: usize,
    tail: usize,
    len: usize,
}

impl RunQueue {
    pub const fn new() -> Self {
        Self {
            entries: [0; RUN_QUEUE_CAPACITY],
            head: 0,
            tail: 0,
            len: 0,
        }
    }

    pub fn push(&mut self, task_id: u8) -> Result<(), PushError> {
        if self.contains(task_id) {
            return Err(PushError::Duplicate);
        }
        if self.len == RUN_QUEUE_CAPACITY {
            return Err(PushError::Full);
        }
        self.entries[self.tail] = task_id;
        self.tail = (self.tail + 1) % RUN_QUEUE_CAPACITY;
        self.len += 1;
        Ok(())
    }

    pub fn pop(&mut self) -> Option<u8> {
        if self.len == 0 {
            return None;
        }
        let task_id = self.entries[self.head];
        self.head = (self.head + 1) % RUN_QUEUE_CAPACITY;
        self.len -= 1;
        Some(task_id)
    }

    pub fn contains(&self, task_id: u8) -> bool {
        (0..self.len)
            .any(|offset| self.entries[(self.head + offset) % RUN_QUEUE_CAPACITY] == task_id)
    }

    pub const fn len(&self) -> usize {
        self.len
    }
}

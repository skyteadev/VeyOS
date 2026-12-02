//! Unified Kernel Input Subsystem and Event Queue.

pub use crate::vdba::ps2::keyboard::{
    get_modifiers, keycode_to_ascii, KeyCode, KeyEvent, KeyState, Modifiers,
};
pub use crate::vdba::ps2::mouse::MouseEvent;

use crate::vdba::ps2::{keyboard, mouse};
use core::sync::atomic::{AtomicUsize, Ordering};

/// Unified Kernel Input Event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    Key(KeyEvent),
    Mouse(MouseEvent),
}

pub const INPUT_QUEUE_SIZE: usize = 256;
static mut INPUT_QUEUE: [Option<InputEvent>; INPUT_QUEUE_SIZE] = [None; INPUT_QUEUE_SIZE];
static INPUT_HEAD: AtomicUsize = AtomicUsize::new(0);
static INPUT_TAIL: AtomicUsize = AtomicUsize::new(0);

/// Push an input event into the kernel-owned unified input queue.
pub fn push_event(event: InputEvent) {
    let head = INPUT_HEAD.load(Ordering::Relaxed);
    let tail = INPUT_TAIL.load(Ordering::Relaxed);
    let next = (head + 1) % INPUT_QUEUE_SIZE;
    if next != tail {
        unsafe {
            INPUT_QUEUE[head] = Some(event);
        }
        INPUT_HEAD.store(next, Ordering::Release);
    }
}

/// Pop the next input event from the kernel input queue.
pub fn pop_event() -> Option<InputEvent> {
    let head = INPUT_HEAD.load(Ordering::Acquire);
    let tail = INPUT_TAIL.load(Ordering::Relaxed);
    if head == tail {
        None
    } else {
        let event = unsafe { INPUT_QUEUE[tail].take() };
        INPUT_TAIL.store((tail + 1) % INPUT_QUEUE_SIZE, Ordering::Relaxed);
        event
    }
}

/// Poll input devices and drain events into the unified event queue.
pub fn poll_input() -> Option<InputEvent> {
    // 1. Poll USB host controller for HID transfers
    crate::vdba::usb::poll();

    // 2. First drain from the queue if events are waiting
    if let Some(event) = pop_event() {
        return Some(event);
    }

    // 3. Poll PS/2 keyboard events
    if let Some(key_ev) = keyboard::poll_key_event() {
        return Some(InputEvent::Key(key_ev));
    }

    // 4. Poll PS/2 mouse events
    if let Some(mouse_ev) = mouse::poll_mouse_event() {
        return Some(InputEvent::Mouse(mouse_ev));
    }

    None
}

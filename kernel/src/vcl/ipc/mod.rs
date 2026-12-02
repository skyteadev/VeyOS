//! VCL Inter-Process Communication and Synchronization Primitives.

pub mod wait_queue;

pub use wait_queue::WaitQueue;

pub mod pipe;

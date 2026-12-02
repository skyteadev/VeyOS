//! Block Device Abstraction Layer.
//!
//! Provides the foundational BlockDevice trait and common error types
//! for storage controllers (AHCI SATA, NVMe, USB Mass Storage, RAM disks).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockError {
    InvalidLba,
    BufferTooSmall,
    NotReady,
    IoError,
    Timeout,
    Unsupported,
    DeviceFault,
    DmaError,
    OutOfBounds,
    ReadOnly,
    NoSpace,
    NoMemory,
    /// Deterministic test-only power-cut boundary; real devices never return this.
    PowerLoss,
}

/// Generic Block Device Interface.
pub trait BlockDevice {
    /// Native sector or block size in bytes (typically 512 or 4096).
    fn block_size(&self) -> usize;

    /// Total number of addressable blocks on the device.
    fn block_count(&self) -> u64;

    /// Read `count` blocks starting from logical block address `lba` into `buffer`.
    fn read_blocks(&mut self, lba: u64, count: usize, buffer: &mut [u8]) -> Result<(), BlockError>;

    /// Write `count` blocks starting from logical block address `lba` from `buffer`.
    fn write_blocks(&mut self, lba: u64, count: usize, buffer: &[u8]) -> Result<(), BlockError>;

    /// Flush any pending write caches to non-volatile storage.
    fn flush(&mut self) -> Result<(), BlockError> {
        Err(BlockError::Unsupported)
    }
}

/// In-Memory Block Device for hardware-independent self-tests and RAM disks.
pub struct MemBlockDevice<const TOTAL_BYTES: usize, const BLOCK_SIZE: usize> {
    data: [u8; TOTAL_BYTES],
}

impl<const TOTAL_BYTES: usize, const BLOCK_SIZE: usize> Default
    for MemBlockDevice<TOTAL_BYTES, BLOCK_SIZE>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const TOTAL_BYTES: usize, const BLOCK_SIZE: usize> MemBlockDevice<TOTAL_BYTES, BLOCK_SIZE> {
    pub const fn new() -> Self {
        Self {
            data: [0u8; TOTAL_BYTES],
        }
    }
}

impl<const TOTAL_BYTES: usize, const BLOCK_SIZE: usize> BlockDevice
    for MemBlockDevice<TOTAL_BYTES, BLOCK_SIZE>
{
    fn block_size(&self) -> usize {
        BLOCK_SIZE
    }

    fn block_count(&self) -> u64 {
        TOTAL_BYTES.checked_div(BLOCK_SIZE).unwrap_or(0) as u64
    }

    fn read_blocks(&mut self, lba: u64, count: usize, buffer: &mut [u8]) -> Result<(), BlockError> {
        let start_byte = (lba as usize)
            .checked_mul(BLOCK_SIZE)
            .ok_or(BlockError::InvalidLba)?;
        let total_bytes = count
            .checked_mul(BLOCK_SIZE)
            .ok_or(BlockError::OutOfBounds)?;

        if buffer.len() < total_bytes {
            return Err(BlockError::BufferTooSmall);
        }

        let end_byte = start_byte
            .checked_add(total_bytes)
            .ok_or(BlockError::OutOfBounds)?;

        if end_byte > self.data.len() {
            return Err(BlockError::OutOfBounds);
        }

        buffer[..total_bytes].copy_from_slice(&self.data[start_byte..end_byte]);
        Ok(())
    }

    fn write_blocks(&mut self, lba: u64, count: usize, buffer: &[u8]) -> Result<(), BlockError> {
        let start_byte = (lba as usize)
            .checked_mul(BLOCK_SIZE)
            .ok_or(BlockError::InvalidLba)?;
        let total_bytes = count
            .checked_mul(BLOCK_SIZE)
            .ok_or(BlockError::OutOfBounds)?;

        if buffer.len() < total_bytes {
            return Err(BlockError::BufferTooSmall);
        }

        let end_byte = start_byte
            .checked_add(total_bytes)
            .ok_or(BlockError::OutOfBounds)?;

        if end_byte > self.data.len() {
            return Err(BlockError::OutOfBounds);
        }

        self.data[start_byte..end_byte].copy_from_slice(&buffer[..total_bytes]);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), BlockError> {
        Ok(())
    }
}

/// Fault injection is absent from ordinary kernel builds. Enable the Cargo
/// feature only for disposable, explicitly selected diagnostic devices.
#[cfg(any(test, feature = "m17-vdfs-fault-injection"))]
pub mod fault_injection {
    use super::{BlockDevice, BlockError};

    const MAX_TRACE: usize = 128;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FaultOperation {
        Read,
        Write,
        Flush,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct FaultTrace {
        pub sequence: u64,
        pub operation: FaultOperation,
        pub lba: u64,
        pub count: usize,
        pub result: Result<(), BlockError>,
    }

    #[derive(Clone, Copy, Debug)]
    pub struct FaultPlan {
        nth_operation: Option<u64>,
        operation: Option<FaultOperation>,
        lba: Option<u64>,
        error: Option<BlockError>,
        crash_after: Option<u64>,
        delay_spins: u32,
    }

    impl FaultPlan {
        pub const fn none() -> Self {
            Self {
                nth_operation: None,
                operation: None,
                lba: None,
                error: None,
                crash_after: None,
                delay_spins: 0,
            }
        }

        pub const fn fail_on_nth(nth: u64, operation: FaultOperation, error: BlockError) -> Self {
            Self {
                nth_operation: Some(nth),
                operation: Some(operation),
                lba: None,
                error: Some(error),
                crash_after: None,
                delay_spins: 0,
            }
        }

        pub const fn fail_lba(operation: FaultOperation, lba: u64, error: BlockError) -> Self {
            Self {
                nth_operation: None,
                operation: Some(operation),
                lba: Some(lba),
                error: Some(error),
                crash_after: None,
                delay_spins: 0,
            }
        }

        /// Simulate power loss before the operation after `successful_ops`.
        pub const fn crash_after(successful_ops: u64) -> Self {
            Self {
                nth_operation: None,
                operation: None,
                lba: None,
                error: None,
                crash_after: Some(successful_ops),
                delay_spins: 0,
            }
        }

        pub const fn with_delay_spins(mut self, spins: u32) -> Self {
            self.delay_spins = spins;
            self
        }
    }

    pub struct FaultInjectDevice<'a, D: BlockDevice + ?Sized> {
        inner: &'a mut D,
        plan: FaultPlan,
        operations: u64,
        trace_len: usize,
        trace: [Option<FaultTrace>; MAX_TRACE],
        power_lost: bool,
    }

    impl<'a, D: BlockDevice + ?Sized> FaultInjectDevice<'a, D> {
        pub fn new(inner: &'a mut D, plan: FaultPlan) -> Self {
            Self {
                inner,
                plan,
                operations: 0,
                trace_len: 0,
                trace: [None; MAX_TRACE],
                power_lost: false,
            }
        }

        pub fn operation_count(&self) -> u64 {
            self.operations
        }

        pub fn trace(&self) -> impl Iterator<Item = &FaultTrace> {
            self.trace[..self.trace_len]
                .iter()
                .filter_map(Option::as_ref)
        }

        pub fn is_power_lost(&self) -> bool {
            self.power_lost
        }

        /// Start a fresh deterministic phase (for example after mount-time
        /// validation) without replacing the underlying disposable device.
        pub fn arm(&mut self, plan: FaultPlan) {
            self.plan = plan;
            self.operations = 0;
            self.trace_len = 0;
            self.trace.fill(None);
            self.power_lost = false;
        }

        fn record(
            &mut self,
            operation: FaultOperation,
            lba: u64,
            count: usize,
            result: Result<(), BlockError>,
        ) {
            if self.trace_len < MAX_TRACE {
                self.trace[self.trace_len] = Some(FaultTrace {
                    sequence: self.operations,
                    operation,
                    lba,
                    count,
                    result,
                });
                self.trace_len += 1;
            }
        }

        fn before(
            &mut self,
            operation: FaultOperation,
            lba: u64,
            count: usize,
        ) -> Result<(), BlockError> {
            for _ in 0..self.plan.delay_spins {
                core::hint::spin_loop();
            }
            if self.power_lost {
                self.operations = self.operations.saturating_add(1);
                self.record(operation, lba, count, Err(BlockError::PowerLoss));
                return Err(BlockError::PowerLoss);
            }
            if self.plan.crash_after.is_some_and(|n| self.operations >= n) {
                self.power_lost = true;
                self.operations = self.operations.saturating_add(1);
                self.record(operation, lba, count, Err(BlockError::PowerLoss));
                return Err(BlockError::PowerLoss);
            }
            self.operations = self.operations.saturating_add(1);
            let request_end = lba.checked_add(count as u64);
            let lba_matches = self.plan.lba.is_none_or(|target| {
                count > 0 && request_end.is_some_and(|end| target >= lba && target < end)
            });
            let matches = self.plan.operation.is_none_or(|op| op == operation)
                && lba_matches
                && self
                    .plan
                    .nth_operation
                    .is_none_or(|nth| nth == self.operations);
            if matches {
                if let Some(error) = self.plan.error {
                    self.record(operation, lba, count, Err(error));
                    return Err(error);
                }
            }
            Ok(())
        }
    }

    impl<D: BlockDevice + ?Sized> BlockDevice for FaultInjectDevice<'_, D> {
        fn block_size(&self) -> usize {
            self.inner.block_size()
        }
        fn block_count(&self) -> u64 {
            self.inner.block_count()
        }
        fn read_blocks(
            &mut self,
            lba: u64,
            count: usize,
            buffer: &mut [u8],
        ) -> Result<(), BlockError> {
            self.before(FaultOperation::Read, lba, count)?;
            let result = self.inner.read_blocks(lba, count, buffer);
            self.record(FaultOperation::Read, lba, count, result);
            result
        }
        fn write_blocks(
            &mut self,
            lba: u64,
            count: usize,
            buffer: &[u8],
        ) -> Result<(), BlockError> {
            self.before(FaultOperation::Write, lba, count)?;
            let result = self.inner.write_blocks(lba, count, buffer);
            self.record(FaultOperation::Write, lba, count, result);
            result
        }
        fn flush(&mut self) -> Result<(), BlockError> {
            self.before(FaultOperation::Flush, 0, 0)?;
            let result = self.inner.flush();
            self.record(FaultOperation::Flush, 0, 0, result);
            result
        }
    }
}

#[cfg(test)]
mod m17_fault_injection_tests {
    use super::fault_injection::*;
    use super::*;

    #[test]
    fn injects_failure_on_exact_operation_and_keeps_trace() {
        let mut backing = MemBlockDevice::<4096, 512>::new();
        let mut dev = FaultInjectDevice::new(
            &mut backing,
            FaultPlan::fail_on_nth(2, FaultOperation::Write, BlockError::IoError),
        );
        let data = [0x5a; 512];
        assert_eq!(dev.write_blocks(0, 1, &data), Ok(()));
        assert_eq!(dev.write_blocks(1, 1, &data), Err(BlockError::IoError));
        assert_eq!(dev.write_blocks(2, 1, &data), Ok(()));
        assert_eq!(dev.operation_count(), 3);
        let failed = dev.trace().nth(1).unwrap();
        assert_eq!(failed.lba, 1);
        assert_eq!(failed.result, Err(BlockError::IoError));
    }

    #[test]
    fn injects_lba_and_flush_failures() {
        let mut backing = MemBlockDevice::<4096, 512>::new();
        let mut dev = FaultInjectDevice::new(
            &mut backing,
            FaultPlan::fail_lba(FaultOperation::Read, 7, BlockError::DeviceFault),
        );
        let mut data = [0; 512];
        assert_eq!(dev.read_blocks(6, 1, &mut data), Ok(()));
        assert_eq!(
            dev.read_blocks(6, 2, &mut data),
            Err(BlockError::DeviceFault)
        );

        let mut backing = MemBlockDevice::<4096, 512>::new();
        let mut dev = FaultInjectDevice::new(
            &mut backing,
            FaultPlan::fail_on_nth(1, FaultOperation::Flush, BlockError::Timeout),
        );
        assert_eq!(dev.flush(), Err(BlockError::Timeout));
    }

    #[test]
    fn simulated_power_loss_stops_all_later_operations() {
        let mut backing = MemBlockDevice::<4096, 512>::new();
        let mut dev = FaultInjectDevice::new(&mut backing, FaultPlan::crash_after(1));
        let data = [0xa5; 512];
        assert_eq!(dev.write_blocks(0, 1, &data), Ok(()));
        assert_eq!(dev.flush(), Err(BlockError::PowerLoss));
        assert_eq!(
            dev.read_blocks(0, 1, &mut [0; 512]),
            Err(BlockError::PowerLoss)
        );
        assert!(dev.is_power_lost());
    }

    #[test]
    fn deterministic_completion_delay_is_bounded_and_traced() {
        let mut backing = MemBlockDevice::<4096, 512>::new();
        let mut dev = FaultInjectDevice::new(&mut backing, FaultPlan::none().with_delay_spins(17));
        assert_eq!(dev.flush(), Ok(()));
        let event = dev.trace().next().unwrap();
        assert_eq!(event.operation, FaultOperation::Flush);
        assert_eq!(event.sequence, 1);
        assert_eq!(event.result, Ok(()));
    }
}

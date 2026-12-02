//! Transport-independent command completion and DMA ownership rules.
//!
//! The hardware adapter and the deterministic host mock both use this module.

use super::{
    GPU_RESP_ERR_INVALID_CONTEXT_ID, GPU_RESP_ERR_INVALID_PARAMETER,
    GPU_RESP_ERR_INVALID_RESOURCE_ID, GPU_RESP_ERR_INVALID_SCANOUT_ID, GPU_RESP_ERR_OUT_OF_MEMORY,
    GPU_RESP_ERR_UNSPEC,
};
use core::sync::atomic::{AtomicU64, Ordering};

pub const MAX_CONTROL_BYTES: usize = 512;

/// Validate the single outstanding control-queue completion used by this
/// driver's two-descriptor request model.
pub const fn validate_used_completion(
    previous: u16,
    observed: u16,
    head: u32,
    length: u32,
    queue_size: u16,
    response_capacity: u32,
) -> bool {
    observed.wrapping_sub(previous) == 1
        && head == 0
        && length >= 4
        && length <= response_capacity
        && queue_size >= 2
}

/// Generation-tagged completion state used by interrupt or polling waiters.
/// Submission arms a generation before notifying the device; completion may
/// arrive before the caller starts waiting without being lost. Reset advances
/// the generation so a late interrupt cannot satisfy a newer request.
pub struct CompletionLatch {
    armed: AtomicU64,
    completed: AtomicU64,
}

impl CompletionLatch {
    pub const fn new() -> Self {
        Self {
            armed: AtomicU64::new(0),
            completed: AtomicU64::new(0),
        }
    }

    pub fn arm(&self, generation: u64) -> bool {
        if generation == 0 {
            return false;
        }
        self.armed.store(0, Ordering::Release);
        self.completed.store(0, Ordering::Relaxed);
        self.armed.store(generation, Ordering::Release);
        self.completed.load(Ordering::Acquire) == generation
    }

    /// Returns false for spurious or stale-generation notifications.
    pub fn signal(&self, generation: u64) -> bool {
        if generation == 0 || self.armed.load(Ordering::Acquire) != generation {
            return false;
        }
        self.completed
            .compare_exchange(0, generation, Ordering::Release, Ordering::Acquire)
            .is_ok()
    }

    pub fn is_complete(&self, generation: u64) -> bool {
        generation != 0 && self.completed.load(Ordering::Acquire) == generation
    }

    /// Cancel one timed-out waiter. A completion racing cancellation is
    /// reported as completed; later stale interrupts are rejected.
    pub fn cancel(&self, generation: u64) -> bool {
        if generation == 0 {
            return false;
        }
        if self.is_complete(generation) {
            return true;
        }
        let _ = self
            .armed
            .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
        self.is_complete(generation)
    }

    pub fn reset(&self) {
        self.armed.store(0, Ordering::Release);
        self.completed.store(0, Ordering::Release);
    }
}

impl Default for CompletionLatch {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportFault {
    QueueFull,
    Timeout,
    StaleCompletion,
    MalformedCompletion,
    DeviceFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetResult {
    Quiesced,
    TimedOut,
}

/// Low-level transport contract. `submit_raw` may return `Timeout` while the
/// device still owns descriptors and DMA buffers. Callers must reset and prove
/// quiescence before reclaiming those buffers.
pub trait ControlTransport {
    fn submit_raw(
        &mut self,
        request: &[u8],
        response: &mut [u8],
        poll_budget: u32,
    ) -> Result<usize, TransportFault>;

    fn reset(&mut self, poll_budget: u32) -> ResetResult;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelState {
    Ready,
    Disabled,
    Quarantined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandError {
    InvalidBuffer,
    QueueFull,
    TimeoutQuiesced,
    TimeoutQuarantined,
    StaleCompletionQuiesced,
    StaleCompletionQuarantined,
    MalformedCompletionQuiesced,
    MalformedCompletionQuarantined,
    DeviceFailureQuiesced,
    DeviceFailureQuarantined,
    ShortResponse,
    OversizedResponse,
    UnexpectedResponse(u32),
    DeviceResponse(u32),
    ChannelUnavailable,
}

/// Publish one bounded command, validate its response, and poison the channel
/// after uncertain completion. A reset acknowledgement is the only transition
/// that permits the transport to return DMA ownership to the caller.
pub fn checked_command<T: ControlTransport>(
    transport: &mut T,
    state: &mut ChannelState,
    request: &[u8],
    response: &mut [u8],
    expected_type: u32,
    minimum_response_len: usize,
    poll_budget: u32,
) -> Result<usize, CommandError> {
    if *state != ChannelState::Ready {
        return Err(CommandError::ChannelUnavailable);
    }
    if request.is_empty()
        || request.len() > MAX_CONTROL_BYTES
        || response.is_empty()
        || response.len() > MAX_CONTROL_BYTES
        || minimum_response_len < 4
        || minimum_response_len > response.len()
        || poll_budget == 0
    {
        return Err(CommandError::InvalidBuffer);
    }

    let completed = match transport.submit_raw(request, response, poll_budget) {
        Ok(length) => length,
        Err(TransportFault::QueueFull) => return Err(CommandError::QueueFull),
        Err(fault) => return Err(poison_after_fault(transport, state, fault, poll_budget)),
    };
    if completed > response.len() || completed > MAX_CONTROL_BYTES {
        return Err(disable_after_protocol_error(
            transport,
            state,
            CommandError::OversizedResponse,
            poll_budget,
        ));
    }
    if completed < minimum_response_len || completed < 4 {
        return Err(disable_after_protocol_error(
            transport,
            state,
            CommandError::ShortResponse,
            poll_budget,
        ));
    }

    let response_type = u32::from_le_bytes([response[0], response[1], response[2], response[3]]);
    if response_type != expected_type {
        let error = if is_gpu_error(response_type) {
            CommandError::DeviceResponse(response_type)
        } else {
            CommandError::UnexpectedResponse(response_type)
        };
        return Err(disable_after_protocol_error(
            transport,
            state,
            error,
            poll_budget,
        ));
    }
    Ok(completed)
}

fn poison_after_fault<T: ControlTransport>(
    transport: &mut T,
    state: &mut ChannelState,
    fault: TransportFault,
    poll_budget: u32,
) -> CommandError {
    let reset = transport.reset(poll_budget);
    *state = match reset {
        ResetResult::Quiesced => ChannelState::Disabled,
        ResetResult::TimedOut => ChannelState::Quarantined,
    };
    match (fault, reset) {
        (TransportFault::QueueFull, _) => CommandError::QueueFull,
        (TransportFault::Timeout, ResetResult::Quiesced) => CommandError::TimeoutQuiesced,
        (TransportFault::Timeout, ResetResult::TimedOut) => CommandError::TimeoutQuarantined,
        (TransportFault::StaleCompletion, ResetResult::Quiesced) => {
            CommandError::StaleCompletionQuiesced
        }
        (TransportFault::StaleCompletion, ResetResult::TimedOut) => {
            CommandError::StaleCompletionQuarantined
        }
        (TransportFault::MalformedCompletion, ResetResult::Quiesced) => {
            CommandError::MalformedCompletionQuiesced
        }
        (TransportFault::MalformedCompletion, ResetResult::TimedOut) => {
            CommandError::MalformedCompletionQuarantined
        }
        (TransportFault::DeviceFailed, ResetResult::Quiesced) => {
            CommandError::DeviceFailureQuiesced
        }
        (TransportFault::DeviceFailed, ResetResult::TimedOut) => {
            CommandError::DeviceFailureQuarantined
        }
    }
}

fn disable_after_protocol_error<T: ControlTransport>(
    transport: &mut T,
    state: &mut ChannelState,
    error: CommandError,
    poll_budget: u32,
) -> CommandError {
    *state = match transport.reset(poll_budget) {
        ResetResult::Quiesced => ChannelState::Disabled,
        ResetResult::TimedOut => ChannelState::Quarantined,
    };
    error
}

fn is_gpu_error(response: u32) -> bool {
    matches!(
        response,
        GPU_RESP_ERR_UNSPEC
            | GPU_RESP_ERR_OUT_OF_MEMORY
            | GPU_RESP_ERR_INVALID_SCANOUT_ID
            | GPU_RESP_ERR_INVALID_RESOURCE_ID
            | GPU_RESP_ERR_INVALID_CONTEXT_ID
            | GPU_RESP_ERR_INVALID_PARAMETER
    )
}

pub const fn feature_set_supported(offered: u64, required: u64) -> bool {
    offered & required == required
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MockPlan {
    Complete,
    Delay(u32),
    Drop,
    QueueFull,
    Stale,
    Malformed,
    DeviceFailed,
}

#[cfg(test)]
pub struct MockTransport {
    plan: MockPlan,
    reset_result: ResetResult,
    response: [u8; MAX_CONTROL_BYTES],
    response_len: usize,
    pub submit_calls: usize,
    pub reset_calls: usize,
    pub polls: u32,
    pub device_may_own_dma: bool,
}

#[cfg(test)]
impl MockTransport {
    pub fn new(plan: MockPlan, reset_result: ResetResult, response: &[u8]) -> Self {
        let mut bytes = [0; MAX_CONTROL_BYTES];
        let copied = response.len().min(bytes.len());
        bytes[..copied].copy_from_slice(&response[..copied]);
        Self {
            plan,
            reset_result,
            response: bytes,
            response_len: response.len(),
            submit_calls: 0,
            reset_calls: 0,
            polls: 0,
            device_may_own_dma: false,
        }
    }
}

#[cfg(test)]
impl ControlTransport for MockTransport {
    fn submit_raw(
        &mut self,
        _request: &[u8],
        response: &mut [u8],
        poll_budget: u32,
    ) -> Result<usize, TransportFault> {
        self.submit_calls += 1;
        if self.plan == MockPlan::QueueFull {
            return Err(TransportFault::QueueFull);
        }
        self.device_may_own_dma = true;
        match self.plan {
            MockPlan::QueueFull => Err(TransportFault::QueueFull),
            MockPlan::Drop => {
                self.polls = poll_budget;
                Err(TransportFault::Timeout)
            }
            MockPlan::Delay(delay) if delay > poll_budget => {
                self.polls = poll_budget;
                Err(TransportFault::Timeout)
            }
            MockPlan::Delay(delay) => {
                self.polls = delay;
                self.complete(response)
            }
            MockPlan::Stale => Err(TransportFault::StaleCompletion),
            MockPlan::Malformed => Err(TransportFault::MalformedCompletion),
            MockPlan::DeviceFailed => Err(TransportFault::DeviceFailed),
            MockPlan::Complete => {
                self.polls = 1;
                self.complete(response)
            }
        }
    }

    fn reset(&mut self, _poll_budget: u32) -> ResetResult {
        self.reset_calls += 1;
        if self.reset_result == ResetResult::Quiesced {
            self.device_may_own_dma = false;
        }
        self.reset_result
    }
}

#[cfg(test)]
impl MockTransport {
    fn complete(&mut self, response: &mut [u8]) -> Result<usize, TransportFault> {
        if self.response_len > response.len() || self.response_len > MAX_CONTROL_BYTES {
            return Err(TransportFault::MalformedCompletion);
        }
        response[..self.response_len].copy_from_slice(&self.response[..self.response_len]);
        self.device_may_own_dma = false;
        Ok(self.response_len)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{GPU_RESP_ERR_INVALID_PARAMETER, GPU_RESP_OK_NODATA};
    use super::*;

    #[test]
    fn completion_before_wait_is_observed() {
        let latch = CompletionLatch::new();
        assert!(!latch.arm(1));
        assert!(latch.signal(1));
        assert!(!latch.signal(1)); // duplicate interrupt cannot wake twice
        assert!(latch.is_complete(1));
    }

    #[test]
    fn completion_during_waiter_registration_is_not_lost() {
        let latch = CompletionLatch::new();
        assert!(!latch.arm(2));
        assert!(latch.signal(2)); // IRQ arrives after registration but before sleep
        assert!(latch.is_complete(2));
    }

    #[test]
    fn spurious_lost_and_stale_completions_do_not_wake_current_generation() {
        let latch = CompletionLatch::new();
        assert!(!latch.signal(7)); // spurious before any submission
        assert!(!latch.arm(0));
        assert!(!latch.arm(7)); // a lost interrupt leaves this false
        assert!(!latch.is_complete(7));
        latch.reset(); // reset/quiescence boundary
        assert!(!latch.signal(7)); // late device interrupt cannot complete epoch 8
        assert!(!latch.arm(8));
        assert!(!latch.is_complete(8));
        assert!(latch.signal(8));
        assert!(latch.is_complete(8));
    }

    #[test]
    fn completion_during_timeout_boundary_remains_generation_scoped() {
        let latch = CompletionLatch::new();
        assert!(!latch.arm(11));
        // Models completion racing with the waiter's final timeout check.
        assert!(latch.signal(11));
        assert!(latch.is_complete(11));
        latch.reset();
        assert!(!latch.is_complete(11));
    }

    #[test]
    fn timeout_cancellation_rejects_late_irq_but_keeps_racing_completion() {
        let latch = CompletionLatch::new();
        assert!(!latch.arm(12));
        assert!(!latch.cancel(12));
        assert!(!latch.signal(12));
        assert!(!latch.is_complete(12));

        assert!(!latch.arm(13));
        assert!(latch.signal(13));
        assert!(latch.cancel(13));
        assert!(latch.is_complete(13));
    }

    #[test]
    fn used_ring_completion_requires_one_expected_valid_head() {
        assert!(validate_used_completion(9, 10, 0, 24, 8, 512));
        assert!(!validate_used_completion(9, 9, 0, 24, 8, 512));
        assert!(!validate_used_completion(9, 11, 0, 24, 8, 512));
        assert!(!validate_used_completion(9, 10, 1, 24, 8, 512));
        assert!(!validate_used_completion(9, 10, 0, 3, 8, 512));
        assert!(!validate_used_completion(9, 10, 0, 513, 8, 512));
    }

    fn response(kind: u32) -> ([u8; 24], usize) {
        let mut bytes = [0; 24];
        bytes[..4].copy_from_slice(&kind.to_le_bytes());
        (bytes, bytes.len())
    }

    fn execute(
        plan: MockPlan,
        reset: ResetResult,
        response_type: u32,
    ) -> (MockTransport, ChannelState, Result<usize, CommandError>) {
        let (bytes, len) = response(response_type);
        let mut io = MockTransport::new(plan, reset, &bytes[..len]);
        let mut state = ChannelState::Ready;
        let mut out = [0u8; 24];
        let result = checked_command(
            &mut io,
            &mut state,
            &[1, 2, 3, 4],
            &mut out,
            GPU_RESP_OK_NODATA,
            24,
            8,
        );
        (io, state, result)
    }

    #[test]
    fn delayed_completion_is_bounded_and_response_checked() {
        let (io, state, result) = execute(
            MockPlan::Delay(3),
            ResetResult::Quiesced,
            GPU_RESP_OK_NODATA,
        );
        assert_eq!(result, Ok(24));
        assert_eq!(state, ChannelState::Ready);
        assert_eq!(io.polls, 3);
        assert_eq!(io.reset_calls, 0);
    }

    #[test]
    fn queue_full_is_reported_without_releasing_or_resetting_dma() {
        let (io, state, result) = execute(
            MockPlan::QueueFull,
            ResetResult::Quiesced,
            GPU_RESP_OK_NODATA,
        );
        assert_eq!(result, Err(CommandError::QueueFull));
        assert_eq!(state, ChannelState::Ready);
        assert_eq!(io.reset_calls, 0);
    }

    #[test]
    fn timeout_resets_before_dma_ownership_can_be_reclaimed() {
        let (io, state, result) =
            execute(MockPlan::Drop, ResetResult::Quiesced, GPU_RESP_OK_NODATA);
        assert_eq!(result, Err(CommandError::TimeoutQuiesced));
        assert_eq!(state, ChannelState::Disabled);
        assert_eq!(io.reset_calls, 1);
        assert!(!io.device_may_own_dma);
    }

    #[test]
    fn failed_reset_quarantines_dma_and_blocks_reuse() {
        let (mut io, mut state, result) =
            execute(MockPlan::Drop, ResetResult::TimedOut, GPU_RESP_OK_NODATA);
        assert_eq!(result, Err(CommandError::TimeoutQuarantined));
        assert_eq!(state, ChannelState::Quarantined);
        assert!(io.device_may_own_dma);
        let mut out = [0u8; 24];
        let again = checked_command(
            &mut io,
            &mut state,
            &[9],
            &mut out,
            GPU_RESP_OK_NODATA,
            24,
            8,
        );
        assert_eq!(again, Err(CommandError::ChannelUnavailable));
        assert_eq!(io.submit_calls, 1);
    }

    #[test]
    fn stale_completion_forces_reset_and_cannot_be_reused() {
        let (io, state, result) =
            execute(MockPlan::Stale, ResetResult::Quiesced, GPU_RESP_OK_NODATA);
        assert_eq!(result, Err(CommandError::StaleCompletionQuiesced));
        assert_eq!(state, ChannelState::Disabled);
        assert_eq!(io.reset_calls, 1);
    }

    #[test]
    fn malformed_and_truncated_responses_are_rejected() {
        let (mut bytes, _) = response(GPU_RESP_OK_NODATA);
        let mut io = MockTransport::new(MockPlan::Complete, ResetResult::Quiesced, &bytes[..3]);
        let mut state = ChannelState::Ready;
        let mut out = [0u8; 24];
        assert_eq!(
            checked_command(
                &mut io,
                &mut state,
                &[1],
                &mut out,
                GPU_RESP_OK_NODATA,
                24,
                8
            ),
            Err(CommandError::ShortResponse)
        );
        assert_eq!(state, ChannelState::Disabled);

        bytes[0..4].copy_from_slice(&GPU_RESP_ERR_INVALID_PARAMETER.to_le_bytes());
        let mut io = MockTransport::new(MockPlan::Complete, ResetResult::Quiesced, &bytes);
        let mut state = ChannelState::Ready;
        assert_eq!(
            checked_command(
                &mut io,
                &mut state,
                &[1],
                &mut out,
                GPU_RESP_OK_NODATA,
                24,
                8
            ),
            Err(CommandError::DeviceResponse(GPU_RESP_ERR_INVALID_PARAMETER))
        );
    }

    #[test]
    fn unsupported_feature_is_rejected_before_device_start() {
        assert!(feature_set_supported(1 << 32, 1 << 32));
        assert!(!feature_set_supported(0, 1 << 32));
    }

    #[test]
    fn mock_delays_are_capped_by_poll_budget() {
        let (io, _, result) = execute(
            MockPlan::Delay(99),
            ResetResult::Quiesced,
            GPU_RESP_OK_NODATA,
        );
        assert_eq!(result, Err(CommandError::TimeoutQuiesced));
        assert_eq!(io.polls, 8);
        assert!(!io.device_may_own_dma);
    }
}

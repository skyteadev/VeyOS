//! VCL Time primitives, clock types, and timers.

use crate::vcl::error::{VclError, VclResult};

/// Clock identifier for clock_gettime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockId {
    Realtime = 0,
    Monotonic = 1,
    ProcessCpuTime = 2,
    ThreadCpuTime = 3,
}

impl ClockId {
    pub fn from_raw(raw: u64) -> VclResult<Self> {
        match raw {
            0 => Ok(Self::Realtime),
            1 => Ok(Self::Monotonic),
            2 => Ok(Self::ProcessCpuTime),
            3 => Ok(Self::ThreadCpuTime),
            _ => Err(VclError::InvalidArgument),
        }
    }
}

/// Standard POSIX Timespec structure.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Timespec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

/// Standard POSIX TimeVal structure.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimeVal {
    pub tv_sec: i64,
    pub tv_usec: i64,
}

/// Read high-resolution TSC timestamp counter from CPU.
#[inline]
pub fn rdtsc() -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        core::arch::asm!("rdtsc", out("eax") low, out("edx") high, options(nomem, nostack));
    }
    ((high as u64) << 32) | (low as u64)
}

/// Retrieve current time for a given clock id.
pub fn clock_gettime(clock: ClockId) -> VclResult<Timespec> {
    if clock != ClockId::Monotonic {
        return Err(VclError::NotImplemented);
    }
    let total_nanos = crate::vdba::timer::now_ns();
    Ok(Timespec {
        tv_sec: (total_nanos / 1_000_000_000) as i64,
        tv_nsec: (total_nanos % 1_000_000_000) as i64,
    })
}

/// Scheduler-backed bounded nanosleep for the requested duration.
pub fn nanosleep(req: &Timespec, rem: Option<&mut Timespec>) -> VclResult<()> {
    if req.tv_sec < 0 || !(0..1_000_000_000).contains(&req.tv_nsec) {
        return Err(VclError::InvalidArgument);
    }

    let target_nanos = (req.tv_sec as u64)
        .checked_mul(1_000_000_000)
        .and_then(|s| s.checked_add(req.tv_nsec as u64))
        .ok_or(VclError::InvalidArgument)?;

    // Bounded scheduler sleep, never spin with syscall IF masked. The active
    // LAPIC clock currently uses nominal 1 ms ticks; this is not POSIX precision.
    if target_nanos > 60_000_000_000 {
        return Err(VclError::InvalidArgument);
    }
    if target_nanos != 0 {
        let hz = crate::vdba::timer::tick::tick_frequency_hz();
        if hz == 0 {
            return Err(VclError::NotImplemented);
        }
        let ticks = (target_nanos as u128 * hz as u128).div_ceil(1_000_000_000) as u64;
        // One extra tick prevents a request just before an IRQ from sleeping short.
        crate::vcl::scheduler::sleep_current(ticks + 1);
    }

    if let Some(r) = rem {
        r.tv_sec = 0;
        r.tv_nsec = 0;
    }

    Ok(())
}

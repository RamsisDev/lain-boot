//! Time keeping with the TSC, calibrated once against `boot::stall`.

use core::arch::x86_64::_rdtsc;
use core::time::Duration;
use uefi::boot;

#[derive(Clone, Copy)]
pub struct Clock {
    /// TSC ticks per microsecond (never 0).
    ticks_per_us: u64,
    start: u64,
}

impl Clock {
    /// Calibrate: count TSC ticks during a 100 ms firmware stall.
    pub fn calibrate() -> Self {
        let t0 = rdtsc();
        boot::stall(Duration::from_micros(100_000));
        let t1 = rdtsc();
        // Guard against a broken/virtualised TSC so the maths never divides by 0.
        let ticks_per_us = (t1.wrapping_sub(t0) / 100_000).max(1);
        Clock { ticks_per_us, start: rdtsc() }
    }

    pub fn ticks_per_us(&self) -> u64 {
        self.ticks_per_us
    }

    /// Microseconds since calibration.
    #[inline]
    pub fn now_us(&self) -> u64 {
        rdtsc().wrapping_sub(self.start) / self.ticks_per_us
    }

    /// Milliseconds since calibration.
    #[inline]
    pub fn now_ms(&self) -> u64 {
        self.now_us() / 1000
    }
}

#[inline]
fn rdtsc() -> u64 {
    // SAFETY: RDTSC is available on every x86_64 CPU.
    unsafe { _rdtsc() }
}

/// Caps a loop to a fixed frame period, sleeping with `boot::stall`.
pub struct FrameLimiter {
    period_us: u64,
    next_us: u64,
}

impl FrameLimiter {
    pub fn new(clock: &Clock, fps: u32) -> Self {
        let period_us = 1_000_000 / fps.clamp(1, 120) as u64;
        FrameLimiter { period_us, next_us: clock.now_us() + period_us }
    }

    /// Sleep until the next frame slot. If we are running late, resync instead
    /// of trying to catch up (no burst of frames after a slow one).
    pub fn wait(&mut self, clock: &Clock) {
        let now = clock.now_us();
        if now < self.next_us {
            boot::stall(Duration::from_micros(self.next_us - now));
            self.next_us += self.period_us;
        } else {
            self.next_us = now + self.period_us;
        }
    }
}

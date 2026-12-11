//! Monotonic clock and environment flags used by the collector's telemetry.
//!
//! `std::time::Instant` panics on `wasm32-unknown-unknown`, and the process
//! environment does not exist there, so the collector reads time through a
//! registered function and reads environment flags only on native targets.
//!
//! On native targets the default clock counts nanoseconds from the first
//! query. On wasm the default clock always returns zero until the host binding
//! registers one with [`set_monotonic_clock`].

use std::sync::atomic::{AtomicPtr, Ordering};

/// A monotonic clock returning nanoseconds from an arbitrary origin.
pub type MonotonicClockFn = fn() -> u64;

static CLOCK: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

/// Registers the clock the collector uses for pause times and telemetry ticks.
/// Replaces any clock registered before.
pub fn set_monotonic_clock(clock: MonotonicClockFn) {
    CLOCK.store(clock as *mut (), Ordering::Release);
}

/// Nanoseconds from the registered clock, or from the target's default clock
/// if none is registered.
#[inline]
pub fn monotonic_ns() -> u64 {
    let raw = CLOCK.load(Ordering::Acquire);
    if raw.is_null() {
        return default_clock();
    }
    // SAFETY: the only non-null value ever stored is a `MonotonicClockFn`
    // converted by `set_monotonic_clock`.
    let clock = unsafe { std::mem::transmute::<*mut (), MonotonicClockFn>(raw) };
    clock()
}

#[cfg(not(target_family = "wasm"))]
fn default_clock() -> u64 {
    use std::{sync::OnceLock, time::Instant};
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let origin = EPOCH.get_or_init(Instant::now);
    u64::try_from(origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

#[cfg(target_family = "wasm")]
fn default_clock() -> u64 {
    0
}

/// Whether the environment variable `name` is `1` or `true` (any case).
/// Always `false` on wasm, which has no process environment.
pub(crate) fn env_flag(name: &str) -> bool {
    #[cfg(not(target_family = "wasm"))]
    {
        std::env::var(name).is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = name;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_clock_replaces_default() {
        fn fixed() -> u64 {
            42
        }
        let before = monotonic_ns();
        let again = monotonic_ns();
        assert!(again >= before);
        set_monotonic_clock(fixed);
        assert_eq!(monotonic_ns(), 42);
        CLOCK.store(std::ptr::null_mut(), Ordering::Release);
    }
}

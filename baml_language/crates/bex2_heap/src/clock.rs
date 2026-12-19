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

/// A snapshot of the active [`MonotonicClockFn`] whose readings are isolated
/// from panics so STW collection telemetry can never abort or corrupt a pause
/// and never mixes timestamps across a mid-pause clock replacement.
#[derive(Clone, Copy)]
pub(crate) struct CapturedClock(MonotonicClockFn);

impl CapturedClock {
    /// Reads the captured clock, returning `None` if the registered callback
    /// panics.
    #[inline]
    pub(crate) fn now(self) -> Option<u64> {
        std::panic::catch_unwind(self.0).ok()
    }
}

/// Captures the currently active monotonic clock (the registered clock, or the
/// target's default clock if none is registered).
#[inline]
pub(crate) fn capture_clock() -> CapturedClock {
    let raw = CLOCK.load(Ordering::Acquire);
    let clock = if raw.is_null() {
        platform::default_clock
    } else {
        // SAFETY: the only non-null value ever stored is a `MonotonicClockFn`
        // converted by `set_monotonic_clock`.
        unsafe { std::mem::transmute::<*mut (), MonotonicClockFn>(raw) }
    };
    CapturedClock(clock)
}

/// Nanoseconds from the registered clock, or from the target's default clock
/// if none is registered.
#[inline]
pub fn monotonic_ns() -> u64 {
    let raw = CLOCK.load(Ordering::Acquire);
    if raw.is_null() {
        return platform::default_clock();
    }
    // SAFETY: the only non-null value ever stored is a `MonotonicClockFn`
    // converted by `set_monotonic_clock`.
    let clock = unsafe { std::mem::transmute::<*mut (), MonotonicClockFn>(raw) };
    clock()
}

/// Whether the environment variable `name` is `1` or `true` (any case).
/// Always `false` on wasm, which has no process environment.
pub(crate) fn env_flag(name: &str) -> bool {
    platform::env_flag(name)
}

/// The environment variable `name` as a whole number, if it is set to one.
/// Always `None` on wasm.
pub(crate) fn env_usize(name: &str) -> Option<usize> {
    platform::env_usize(name)
}

/// Receives each collection's stats line (see [`set_gc_stats_sink`]).
pub type GcStatsSinkFn = fn(&str);

static GC_STATS_SINK: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

/// Turns per-collection stats lines on and sends them to `sink`, or, with
/// `None`, back to the default: stderr, only when `BAML_GC_STATS=1` (never on
/// wasm, which has no environment).
pub fn set_gc_stats_sink(sink: Option<GcStatsSinkFn>) {
    GC_STATS_SINK.store(
        sink.map_or(std::ptr::null_mut(), |f| f as *mut ()),
        Ordering::Release,
    );
}

/// Whether stats lines are wanted: a sink is registered, or `BAML_GC_STATS=1`.
pub(crate) fn gc_stats_enabled() -> bool {
    static ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !GC_STATS_SINK.load(Ordering::Acquire).is_null()
        || *ENV.get_or_init(|| env_flag("BAML_GC_STATS"))
}

/// Writes one stats line to the registered sink, or to stderr.
pub(crate) fn emit_gc_stats(line: &str) {
    let raw = GC_STATS_SINK.load(Ordering::Acquire);
    if raw.is_null() {
        #[allow(clippy::print_stderr)]
        {
            eprintln!("{line}");
        }
    } else {
        // SAFETY: the only non-null value ever stored is a `GcStatsSinkFn`
        // converted by `set_gc_stats_sink`.
        let sink = unsafe { std::mem::transmute::<*mut (), GcStatsSinkFn>(raw) };
        sink(line);
    }
}

/// Write-barrier counts that compiled code built with barrier counting adds to,
/// through each mutator header's `barrier_counts` pointer: `[executed,
/// clean->dirty]`. Zero unless the program was built that way.
pub static BARRIER_COUNTS: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

#[cfg(not(target_family = "wasm"))]
mod platform {
    use std::{sync::OnceLock, time::Instant};

    pub(super) fn default_clock() -> u64 {
        static EPOCH: OnceLock<Instant> = OnceLock::new();
        let origin = EPOCH.get_or_init(Instant::now);
        u64::try_from(origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    pub(super) fn env_flag(name: &str) -> bool {
        std::env::var(name).is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    }

    pub(super) fn env_usize(name: &str) -> Option<usize> {
        std::env::var(name).ok()?.trim().parse().ok()
    }
}

#[cfg(target_family = "wasm")]
mod platform {
    pub(super) const fn default_clock() -> u64 {
        0
    }

    pub(super) const fn env_flag(_name: &str) -> bool {
        false
    }

    pub(super) const fn env_usize(_name: &str) -> Option<usize> {
        None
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

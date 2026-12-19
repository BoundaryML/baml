use std::sync::atomic::{AtomicPtr, Ordering};

pub type MonotonicClockFn = fn() -> u64;

static CLOCK: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

pub fn set_monotonic_clock(clock: MonotonicClockFn) {
    CLOCK.store(clock as *mut (), Ordering::Release);
}

#[derive(Clone, Copy)]
pub(crate) struct CapturedClock(MonotonicClockFn);

impl CapturedClock {
    #[inline]
    pub(crate) fn now(self) -> Option<u64> {
        std::panic::catch_unwind(self.0).ok()
    }
}

#[inline]
pub(crate) fn capture_clock() -> CapturedClock {
    let raw = CLOCK.load(Ordering::Acquire);
    let clock = if raw.is_null() {
        platform::default_clock
    } else {
        unsafe { std::mem::transmute::<*mut (), MonotonicClockFn>(raw) }
    };
    CapturedClock(clock)
}

#[inline]
pub fn monotonic_ns() -> u64 {
    let raw = CLOCK.load(Ordering::Acquire);
    if raw.is_null() {
        return platform::default_clock();
    }
    let clock = unsafe { std::mem::transmute::<*mut (), MonotonicClockFn>(raw) };
    clock()
}

pub(crate) fn env_flag(name: &str) -> bool {
    platform::env_flag(name)
}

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
}

#[cfg(target_family = "wasm")]
mod platform {
    pub(super) const fn default_clock() -> u64 {
        0
    }

    pub(super) const fn env_flag(_name: &str) -> bool {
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

use std::time::Duration;

pub fn wait(base: Duration, units: usize) -> Duration {
    let scale = units.saturating_add(1) as u128;
    let nanos = base.as_nanos().saturating_mul(scale.saturating_mul(scale));
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

pub const SPIN_PROBES: usize = 64;
pub const YIELD_PROBES: usize = 256;
pub const SLEEP_PROBE_DURATION: Duration = Duration::from_micros(50);

pub const MODEL_PROBES: usize = 1;

const _: () = assert!(SPIN_PROBES < YIELD_PROBES);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_grows_quadratically_from_the_base_and_saturates() {
        let base = Duration::from_micros(10);
        assert_eq!(wait(base, 0), Duration::from_micros(10));
        assert_eq!(wait(base, 1), Duration::from_micros(40));
        assert_eq!(wait(base, 9), Duration::from_millis(1));
        assert_eq!(wait(base, usize::MAX), Duration::from_nanos(u64::MAX));
        assert_eq!(wait(Duration::MAX, 1), Duration::from_nanos(u64::MAX));
    }
}

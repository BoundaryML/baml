use std::time::Duration;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockMode {
    Auto,
    Monotonic,
}
pub const DEFAULT_MODE: ClockMode = ClockMode::Auto;
pub const VALIDATION_INTERVAL_DURATION: Duration = Duration::from_millis(100);
pub const ACCURACY_TARGET_NS: u64 = 1_000_000;
pub const MAX_DRIFT_PPB: u64 = 100_000;
pub const DISCONTINUITY_MARGIN_NS: u64 = 250_000;
pub const MAX_SAMPLE_UNCERTAINTY_NS: u64 = 50_000;
pub const SCALE_CHECK_INTERVAL_DURATION: Duration = Duration::from_millis(50);
pub const MAX_RATE_ERROR_PPB: u64 = 100_000;
pub const RATE_ERROR_FLOOR_PPB: u64 = 10_000;
pub const PROBE_ATTEMPTS: usize = 3;
pub const EARLY_PROBE_WIDTH_NS: u64 = 1_000;
pub const CALIBRATION_MIN_DURATION: Duration = Duration::from_millis(20);
pub const CALIBRATION_MAX_ERROR_NS: u32 = 100;
pub const CALIBRATION_TIMEOUT_DURATION: Duration = Duration::from_millis(200);
pub const CALIBRATION_MIN_SAMPLES: u64 = 500;
const _: () = assert!(DISCONTINUITY_MARGIN_NS < ACCURACY_TARGET_NS);
const _: () = assert!(RATE_ERROR_FLOOR_PPB <= MAX_RATE_ERROR_PPB);

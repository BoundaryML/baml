#[repr(align(128))]
pub struct Padded<T>(pub T);
pub const FRAME_TELEMETRY_BYTES: usize = 40;
pub const TIMING_RECORD_MAX_BYTES: usize = 32;
pub const SPAN_RECORD_MAX_BYTES: usize = 56;
pub const AGGREGATE_DELTA_BYTES: usize = 56;
pub const AGGREGATE_TOTALS_BYTES: usize = 48;
pub const DECODER_CONTEXT_BYTES: usize = 16;

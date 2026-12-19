pub const PAGE_SIZE: usize = 256;
pub const POLICY_SLOTS: usize = u16::MAX as usize + 1;
pub const PAGE_COUNT: usize = POLICY_SLOTS / PAGE_SIZE;
const _: () = assert!(PAGE_SIZE > 0 && POLICY_SLOTS.is_multiple_of(PAGE_SIZE));

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent resolved capture requirements"
)]
pub struct TelemetryPolicy<Threshold> {
    pub span_from_entry: bool,
    pub promotion_duration_threshold: Option<Threshold>,
    pub promote_errors: bool,
    pub capture_inputs: bool,
    pub capture_output: bool,
    pub capture_error: bool,
}
impl<T> TelemetryPolicy<T> {
    pub const NONE: Self = Self {
        span_from_entry: false,
        promotion_duration_threshold: None,
        promote_errors: false,
        capture_inputs: false,
        capture_output: false,
        capture_error: false,
    };
}
pub const AI_CAPTURE_INPUTS: bool = true;
pub const AI_CAPTURE_OUTPUT: bool = true;
pub const AI_CAPTURE_ERROR: bool = true;

pub const SPAN_CAPTURE_ERROR: bool = true;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvocationMode {
    Hidden,
    Timing,
    Span,
}

pub const BYTECODE_DEFAULT_MODE: InvocationMode = InvocationMode::Timing;
pub const NATIVE_DEFAULT_MODE: InvocationMode = InvocationMode::Hidden;
pub const AI_DEFAULT_MODE: InvocationMode = InvocationMode::Span;
pub const CALL_PATH_CACHE_SLOTS: usize = 256;

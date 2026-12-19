use std::{num::NonZeroUsize, time::Duration};
pub const CHUNK_CAPACITY: NonZeroUsize = NonZeroUsize::new(256).unwrap();
pub const DRAIN_BATCH_CHUNKS: usize = 8;
pub const WAKE_BATCH_CHUNKS: usize = 8;
pub const CHUNKS_PER_PRODUCER_PER_LANE: usize = 2;
pub const OVERAGE_WAIT_BASE_DURATION: Duration = Duration::from_micros(10);
pub const OVERAGE_UNIT_CHUNKS: usize = 8;

pub fn overage_wait(base: Duration, overage_chunks: usize) -> Duration {
    crate::overage::wait(base, overage_chunks / OVERAGE_UNIT_CHUNKS)
}
pub const PREALLOCATE: bool = false;
pub const IDLE_PROBES: usize = 64;
pub const MIN_PRODUCER_SLOTS: usize = 64;
pub const MODEL_IDLE_PROBES: usize = 1;

#[derive(Clone, Copy, Debug)]
pub struct ChunkConfig {
    pub chunk_capacity: NonZeroUsize,
    pub timing_chunks: NonZeroUsize,
    pub span_chunks: NonZeroUsize,
    pub max_producers: NonZeroUsize,
    pub preallocate: bool,
    pub overage_wait_base: Duration,
}
impl Default for ChunkConfig {
    fn default() -> Self {
        let producers = std::thread::available_parallelism()
            .map_or(MIN_PRODUCER_SLOTS, |n| n.get().max(MIN_PRODUCER_SLOTS));
        Self::for_producers(NonZeroUsize::new(producers).unwrap())
    }
}
impl ChunkConfig {
    pub fn for_producers(producers: NonZeroUsize) -> Self {
        let chunks = producers
            .get()
            .checked_mul(CHUNKS_PER_PRODUCER_PER_LANE)
            .and_then(NonZeroUsize::new)
            .expect("telemetry chunk count overflow");
        Self {
            chunk_capacity: CHUNK_CAPACITY,
            timing_chunks: chunks,
            span_chunks: chunks,
            max_producers: producers,
            preallocate: PREALLOCATE,
            overage_wait_base: OVERAGE_WAIT_BASE_DURATION,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct RingConfig {
    pub timing_capacity: NonZeroUsize,
    pub span_capacity: NonZeroUsize,
    pub processors: NonZeroUsize,
    pub max_pairs: NonZeroUsize,
}
const _: () = assert!(MIN_PRODUCER_SLOTS > 0 && CHUNKS_PER_PRODUCER_PER_LANE > 0);
const _: () = assert!(!OVERAGE_WAIT_BASE_DURATION.is_zero() && OVERAGE_UNIT_CHUNKS > 0);
const _: () = assert!(DRAIN_BATCH_CHUNKS > 0 && WAKE_BATCH_CHUNKS > 0);

use std::{num::NonZeroUsize, time::Duration};

pub const REQUESTED_BATCH_CHUNKS: NonZeroUsize = NonZeroUsize::new(8).unwrap();
pub const COMBINING_SLOTS: usize = 16;
pub const CACHE_FLUSH_INTERVAL_DURATION: Duration = Duration::from_secs(1);
pub const NO_SINK_MAX_NODES: NonZeroUsize = NonZeroUsize::new(4096).unwrap();

pub const THREADS_PER_RUNTIME: usize = 1;
pub const STARTUP_CHANNEL_CAPACITY: usize = 1;
pub const FUTURE_ERROR_LINKS: usize = 4096;
pub const UNLIMITED_PUBLISHER_BATCH: usize = usize::MAX;
const _: () = assert!(COMBINING_SLOTS > 1 && COMBINING_SLOTS.is_power_of_two());

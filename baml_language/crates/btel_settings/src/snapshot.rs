pub const INITIAL_OBJECTS: usize = 8;
pub const INITIAL_ENTRIES: usize = 8;
pub const INITIAL_BYTES: usize = 0;
pub const INITIAL_VALUES: usize = 4;
pub const RETENTION_BUDGET_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_RETAINED_ALLOCATION_BYTES: usize = 256 * 1024;

pub const CAPTURE_BUDGET_BASE_BYTES: usize = 64 * 1024 * 1024;
pub const CAPTURE_BUDGET_BYTES_PER_PRODUCER: usize = 1024 * 1024;

pub fn capture_budget_bytes(producers: usize) -> usize {
    producers
        .saturating_mul(CAPTURE_BUDGET_BYTES_PER_PRODUCER)
        .saturating_add(CAPTURE_BUDGET_BASE_BYTES)
}
const _: () = assert!(CAPTURE_BUDGET_BASE_BYTES > 0);

pub const OVERAGE_WAIT_BASE_DURATION: std::time::Duration = std::time::Duration::from_micros(10);
pub const OVERAGE_UNIT_BYTES: usize = 1024 * 1024;

pub fn overage_wait(overage_bytes: usize) -> std::time::Duration {
    crate::overage::wait(
        OVERAGE_WAIT_BASE_DURATION,
        overage_bytes / OVERAGE_UNIT_BYTES,
    )
}
const _: () = assert!(!OVERAGE_WAIT_BASE_DURATION.is_zero() && OVERAGE_UNIT_BYTES > 0);

pub const COPY_HASH_BATCH_BYTES: usize = 16 * 1024;
pub const GATHERED_HASH_BYTES: usize = 64 * 1024;

pub const SPLIT_UNIT_BYTES: u64 = 64 * 1024;
pub const SPLIT_LEAF_BYTES: u64 = 16 * 1024;

pub const MAX_LEAF_BYTES: usize = 1 << 30;

pub const RECENT_CAPTURE_IDS: usize = 4096;

pub const CARRIED_GROUPS: usize = 4096;

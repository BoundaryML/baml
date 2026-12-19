pub const ID_RANGE_SIZE: u64 = 4096;
pub const SHARD_BITS: u32 = 6;
pub const SHARD_COUNT: usize = 1 << SHARD_BITS;
pub const HASH_MULTIPLIER: u64 = 0x9e37_79b9_7f4a_7c15;
pub const SHRINK_OCCUPANCY_DIVISOR: usize = 4;
pub const RETAINED_CAPACITY_MULTIPLIER: usize = 2;
const _: () = assert!(SHARD_BITS > 0 && SHARD_BITS < usize::BITS);

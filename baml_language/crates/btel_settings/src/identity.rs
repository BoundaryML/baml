/// **Measure first if refills are material.** Larger ranges amortize rare global atomic
/// refills but waste more IDs on worker retirement; TLS access remains.
pub const ID_RANGE_SIZE: u64 = 4096;
/// **Algorithm choice; measure first.** High product bits distribute sequential/periodic IDs.
/// Require distribution and workload measurements before replacing it.
pub const HASH_MULTIPLIER: u64 = 0x9e37_79b9_7f4a_7c15;

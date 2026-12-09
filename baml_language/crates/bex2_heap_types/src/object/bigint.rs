use crate::{ObjectHeader, ObjectTail, ThinAccess};

/// A `bigint`.
#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct BigIntObject {
    pub(crate) header: ObjectHeader,
    pub limb_count: u64,
    /// Length is `limb_count`. Two's complement, least significant first: as
    /// few limbs as hold the value with its sign, and never none.
    pub limbs: [u64],
}

// SAFETY: the tail is the limbs.
#[expect(unsafe_code)]
unsafe impl ObjectTail for BigIntObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.limb_count
    }
}

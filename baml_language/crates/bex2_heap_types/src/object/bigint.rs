use crate::{ObjectHeader, ObjectTail, ThinAccess};

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct BigIntObject {
    pub(crate) header: ObjectHeader,
    pub limb_count: u64,
    pub limbs: [u64],
}

#[expect(unsafe_code)]
unsafe impl ObjectTail for BigIntObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.limb_count
    }
}

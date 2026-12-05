use crate::{ObjectHeader, ObjectTail, ThinAccess, ThinPtr, TypeObject, Value};

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct TupleObject {
    pub(crate) header: ObjectHeader,
    pub len: u32,
    pub data: [TupleSlot],
}

// SAFETY: the tail is the elements.
#[expect(unsafe_code)]
unsafe impl ObjectTail for TupleObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.len)
    }
}

#[repr(C, align(16))]
pub struct TupleSlot {
    pub ty: ThinPtr<TypeObject>,
    pub value: Value,
}

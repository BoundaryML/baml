use crate::{ObjectHeader, ObjectLayout, SharedValue, Value};

/// A local variable that a closure captures.
#[repr(C, align(16))]
pub struct CellObject {
    pub(crate) header: ObjectHeader,
    pub value: SharedValue,
}
const _: () = assert!(::core::mem::size_of::<CellObject>() == 32);
const _: () = assert!(::core::mem::offset_of!(CellObject, value) == 16);

impl CellObject {
    pub const fn new(value: Value) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Cell),
            value: SharedValue::new(value),
        }
    }
}

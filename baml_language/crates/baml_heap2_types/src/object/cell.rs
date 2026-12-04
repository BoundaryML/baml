use crate::{ObjectHeader, SharedValue};

/// A local variable that a closure captures.
#[repr(C, align(16))]
pub struct CellObject {
    pub(crate) header: ObjectHeader,
    pub value: SharedValue,
}
const _: () = assert!(::core::mem::size_of::<CellObject>() == 32);
const _: () = assert!(::core::mem::offset_of!(CellObject, value) == 16);

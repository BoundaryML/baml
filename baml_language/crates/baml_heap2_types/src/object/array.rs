use crate::{
    ObjectHeader, ObjectTail, SharedValue, ThinAccess, ThinPtr, TypeObject, WritableLayout,
};

/// A `T[]`.
///
/// The elements are in a separate storage object, so the address of the array
/// does not change when it grows.
#[repr(C, align(16))]
pub struct ArrayObject {
    pub(crate) header: ObjectHeader,
    pub len: u64,
    /// The element type.
    pub ty: ThinPtr<TypeObject>,
    /// The storage object, not its first element.
    pub ptr: ThinPtr<ArrayStorageObject>,
}
const _: () = assert!(::core::mem::size_of::<ArrayObject>() == 32);

// SAFETY: nothing in this crate reads the length or the storage of an array
// to decide what memory to touch.
#[expect(unsafe_code)]
unsafe impl WritableLayout for ArrayObject {}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct ArrayStorageObject {
    pub(crate) header: ObjectHeader,
    pub capacity: u64,
    /// Length is `capacity`.
    pub data: [SharedValue],
}

// SAFETY: there is an element for all of the capacity, used or not.
#[expect(unsafe_code)]
unsafe impl ObjectTail for ArrayStorageObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.capacity
    }
}

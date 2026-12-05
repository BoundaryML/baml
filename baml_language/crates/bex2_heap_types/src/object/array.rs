use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, SharedValue, ThinAccess, ThinPtr, TypeObject,
    WritableLayout,
};

/// A `T[]`.
///
/// The elements are in a separate storage object, so the address of the array
/// does not change when it grows.
#[repr(C, align(16))]
pub struct ArrayObject {
    pub(crate) header: ObjectHeader,
    /// The element type.
    pub ty: ThinPtr<TypeObject>,
    pub len: u64,
    /// The storage object, not its first element.
    pub ptr: ThinPtr<ArrayStorageObject>,
}
const _: () = assert!(::core::mem::size_of::<ArrayObject>() == 32);
const _: () = assert!(::core::mem::offset_of!(ArrayObject, ty) == 8);
const _: () = assert!(::core::mem::offset_of!(ArrayObject, len) == 16);
const _: () = assert!(::core::mem::offset_of!(ArrayObject, ptr) == 24);

impl ArrayObject {
    pub const fn new(ty: ThinPtr<TypeObject>, len: u64, ptr: ThinPtr<ArrayStorageObject>) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Array),
            ty,
            len,
            ptr,
        }
    }
}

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
const _: () = assert!(::core::mem::offset_of!(ArrayStorageObject, capacity) == 8);
const _: () = assert!(ArrayStorageObject::DATA_OFFSET == 16);

impl ArrayStorageObject {
    #[expect(unsafe_code)]
    pub const DATA_OFFSET: usize = {
        #[repr(C, align(16))]
        struct Scratch([u8; 64]);
        let scratch = Scratch([0; 64]);
        let base = &raw const scratch;
        let wide = ::core::ptr::slice_from_raw_parts(base.cast::<SharedValue>(), 0) as *const Self;
        // SAFETY: only the address of `data` is taken, and the prefix fits inside `Scratch`.
        unsafe {
            (&raw const (*wide).data)
                .cast::<u8>()
                .offset_from_unsigned(base.cast::<u8>())
        }
    };

    pub const fn alloc_size(capacity: usize) -> Option<usize> {
        match capacity.checked_mul(::core::mem::size_of::<SharedValue>()) {
            Some(bytes) => Self::DATA_OFFSET.checked_add(bytes),
            None => None,
        }
    }
}

// SAFETY: there is an element for all of the capacity, used or not.
#[expect(unsafe_code)]
unsafe impl ObjectTail for ArrayStorageObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.capacity
    }
}

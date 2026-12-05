use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, SharedValue, ThinAccess, ThinPtr, TypeObject,
    WritableLayout,
};

/// A `T[]`.
///
/// The elements are in a separate storage object, so the address of the array
/// does not change when it grows. `(len, ptr)` sits at offset 16 (16-byte
/// aligned) so wait-free readers can snapshot `(len, ptr)` in one 128-bit load.
#[repr(C, align(16))]
pub struct ArrayObject {
    pub(crate) header: ObjectHeader,
    /// The element type, or `None` if untyped/unknown.
    pub ty: Option<ThinPtr<TypeObject>>,
    pub len: u64,
    /// The storage object, not its first element.
    pub ptr: Option<ThinPtr<ArrayStorageObject>>,
}
const _: () = assert!(::core::mem::size_of::<ArrayObject>() == 32);
const _: () = assert!(::core::mem::offset_of!(ArrayObject, ty) == 8);
const _: () = assert!(::core::mem::offset_of!(ArrayObject, len) == 16);
const _: () = assert!(::core::mem::offset_of!(ArrayObject, ptr) == 24);

impl ArrayObject {
    pub const fn new(
        ty: Option<ThinPtr<TypeObject>>,
        len: u64,
        ptr: Option<ThinPtr<ArrayStorageObject>>,
    ) -> Self {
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
const _: () = assert!(tail_offset_of!(ArrayStorageObject, data) == 16);

impl ArrayStorageObject {
    pub const DATA_OFFSET: usize = tail_offset_of!(Self, data);

    /// Total 16-byte-aligned allocation size in bytes for `cap` elements.
    #[inline]
    pub const fn alloc_size(cap: usize) -> usize {
        Self::DATA_OFFSET + cap * ::core::mem::size_of::<SharedValue>()
    }

    /// Returns a mutable pointer to element `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`ArrayStorageObject`].
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn data_ptr(ptr: *mut Self) -> *mut SharedValue {
        // SAFETY: caller's contract.
        unsafe { (&raw mut (*ptr).data).cast::<SharedValue>() }
    }

    /// Returns a mutable pointer to element `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`ArrayStorageObject`].
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn data_ptr_raw(ptr: *mut u8) -> *mut SharedValue {
        // SAFETY: caller's contract.
        unsafe { ptr.add(Self::DATA_OFFSET).cast::<SharedValue>() }
    }
}

// SAFETY: there is an element for all of the capacity, used or not.
#[expect(unsafe_code)]
unsafe impl ObjectTail for ArrayStorageObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.capacity
    }
}

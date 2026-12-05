use crate::{ObjectHeader, ObjectTail, ThinAccess, ThinPtr, TypeObject, Value};

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct TupleObject {
    pub(crate) header: ObjectHeader,
    pub len: u32,
    pub data: [TupleSlot],
}
const _: () = assert!(::core::mem::offset_of!(TupleObject, len) == 4);
const _: () = assert!(tail_offset_of!(TupleObject, data) == 16);

impl TupleObject {
    pub const DATA_OFFSET: usize = tail_offset_of!(Self, data);

    /// Total 16-byte-aligned allocation size in bytes for `len` tuple slots.
    #[inline]
    pub const fn alloc_size(len: usize) -> usize {
        Self::DATA_OFFSET + len * ::core::mem::size_of::<TupleSlot>()
    }

    /// Returns a mutable pointer to slot `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`TupleObject`].
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn data_ptr(ptr: *mut Self) -> *mut TupleSlot {
        // SAFETY: caller's contract.
        unsafe { (&raw mut (*ptr).data).cast::<TupleSlot>() }
    }

    /// Returns a mutable pointer to slot `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`TupleObject`].
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn data_ptr_raw(ptr: *mut u8) -> *mut TupleSlot {
        // SAFETY: caller's contract.
        unsafe { ptr.add(Self::DATA_OFFSET).cast::<TupleSlot>() }
    }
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
const _: () = assert!(::core::mem::size_of::<TupleSlot>() == 32);
const _: () = assert!(::core::mem::offset_of!(TupleSlot, ty) == 0);
const _: () = assert!(::core::mem::offset_of!(TupleSlot, value) == 16);

use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, SharedValue, ThinAccess, ThinPtr, TypeObject,
    WritableLayout,
};

#[repr(C, align(16))]
pub struct ArrayObject {
    pub(crate) header: ObjectHeader,
    pub ty: ThinPtr<TypeObject>,
    pub len: u64,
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

#[expect(unsafe_code)]
unsafe impl WritableLayout for ArrayObject {}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct ArrayStorageObject {
    pub(crate) header: ObjectHeader,
    pub capacity: u64,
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

#[expect(unsafe_code)]
unsafe impl ObjectTail for ArrayStorageObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.capacity
    }
}

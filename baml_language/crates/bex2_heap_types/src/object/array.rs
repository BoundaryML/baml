use std::sync::atomic::{AtomicU64, Ordering};

use baml_type::RealizedTy;

use crate::{
    ClassKind, ClassObject, ObjectHeader, ObjectLayout, ObjectTail, SharedValue, TAG_OBJ_ARRAY,
    TAG_OBJ_MAP, TAG_OBJ_STRING, ThinAccess, ThinPtr, TruncatedTypeTag, TypeHead, TypeObject,
    Value, WritableLayout, truncate_class_tag,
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

/// The elements of an [`ArrayObject`].
///
/// When the element type allows a single tag, the storage is *packed*: the tag
/// is in `elem_tag`, and `data` holds only payloads, two to a slot. If the tag is
/// that of an object, an element may also be `null`, whose payload is 0.
/// Otherwise each slot is an element.
#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct ArrayStorageObject {
    pub(crate) header: ObjectHeader,
    /// The tag of every element if packed, else [`TruncatedTypeTag::NULL`].
    pub elem_tag: TruncatedTypeTag,
    /// How many elements there is room for.
    pub capacity: u64,
    /// Read the elements through [`ElemsPtr`], which knows how they are laid out.
    pub data: [SharedValue],
}
const _: () = assert!(::core::mem::offset_of!(ArrayStorageObject, elem_tag) == 4);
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

    /// The `elem_tag` of the storage of an array whose element type is `elem`.
    ///
    /// Arrays are invariant, so the element type rules out any other tag for as
    /// long as the array lives. Code compiled to WebAssembly reads slots only.
    pub fn elem_tag_for(elem: &RealizedTy<TypeHead>) -> TruncatedTypeTag {
        match elem {
            _ if cfg!(target_arch = "wasm32") => TruncatedTypeTag::NULL,
            RealizedTy::Int => TruncatedTypeTag::INT,
            RealizedTy::Float => TruncatedTypeTag::FLOAT,
            RealizedTy::Bool => TruncatedTypeTag::BOOL,
            RealizedTy::Union(members) => match &**members {
                [elem, RealizedTy::Null] | [RealizedTy::Null, elem] => Self::object_tag_for(elem),
                _ => TruncatedTypeTag::NULL,
            },
            elem => Self::object_tag_for(elem),
        }
    }

    /// The tag of every value of type `ty`, if they are all objects and it is the
    /// whole of their header.
    fn object_tag_for(ty: &RealizedTy<TypeHead>) -> TruncatedTypeTag {
        match ty {
            RealizedTy::String => TAG_OBJ_STRING,
            RealizedTy::List(_) => TAG_OBJ_ARRAY,
            RealizedTy::Map { .. } => TAG_OBJ_MAP,
            RealizedTy::Class(head, _) => {
                // SAFETY: the head of a class type declares a class, which is live
                // as long as the type is.
                #[expect(unsafe_code)]
                let class = unsafe { head.declaration().cast::<ClassObject>().as_ref() };
                // The header of a panic also has a flag.
                if class.kind().contains(ClassKind::PANIC) {
                    TruncatedTypeTag::NULL
                } else {
                    truncate_class_tag(head.type_tag())
                }
            }
            _ => TruncatedTypeTag::NULL,
        }
    }

    /// How many slots `capacity` elements take.
    pub const fn slot_count(capacity: u64, elem_tag: TruncatedTypeTag) -> u64 {
        if elem_tag.raw() == TruncatedTypeTag::NULL.raw() {
            capacity
        } else {
            capacity.div_ceil(2)
        }
    }

    pub const fn alloc_size(slots: usize) -> Option<usize> {
        match slots.checked_mul(::core::mem::size_of::<SharedValue>()) {
            Some(bytes) => Self::DATA_OFFSET.checked_add(bytes),
            None => None,
        }
    }
}

// SAFETY: there is room for all of the capacity, used or not.
#[expect(unsafe_code)]
unsafe impl ObjectTail for ArrayStorageObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        Self::slot_count(prefix.capacity, prefix.elem_tag)
    }
}

/// Points at the first element of an [`ArrayStorageObject`].
#[derive(Clone, Copy)]
pub struct ElemsPtr {
    slots: *mut SharedValue,
    tag: TruncatedTypeTag,
}

#[expect(unsafe_code)]
impl ElemsPtr {
    /// # Safety
    ///
    /// `storage` is a live [`ArrayStorageObject`].
    #[inline]
    #[expect(clippy::cast_ptr_alignment, reason = "an object is aligned to 16")]
    pub const unsafe fn new(storage: *mut u8) -> Self {
        // SAFETY: the caller's contract, and nothing writes `elem_tag` after the
        // object is made.
        unsafe {
            Self {
                slots: storage.add(ArrayStorageObject::DATA_OFFSET).cast(),
                tag: storage
                    .add(::core::mem::offset_of!(ArrayStorageObject, elem_tag))
                    .cast::<TruncatedTypeTag>()
                    .read(),
            }
        }
    }

    const fn is_packed(self) -> bool {
        self.tag.raw() != TruncatedTypeTag::NULL.raw()
    }

    /// The payload of element `i`, if packed.
    ///
    /// # Safety
    ///
    /// As for [`Self::get`].
    const unsafe fn payload<'a>(self, i: usize) -> &'a AtomicU64 {
        // SAFETY: the caller's contract.
        unsafe { &*self.slots.cast::<AtomicU64>().add(i) }
    }

    /// Element `i`.
    ///
    /// # Safety
    ///
    /// `i` is less than the capacity, and the storage is live.
    #[inline]
    pub unsafe fn get(self, i: usize) -> Value {
        // SAFETY: the caller's contract.
        unsafe {
            if self.is_packed() {
                let payload = self.payload(i).load(Ordering::Relaxed);
                if payload == 0 && self.tag.is_object() {
                    Value::NULL
                } else {
                    Value::of(self.tag, payload)
                }
            } else {
                (*self.slots.add(i)).get_relaxed()
            }
        }
    }

    /// Writes element `i` with no write barrier, and returns its address.
    ///
    /// # Panics
    ///
    /// If the storage is packed and `value` is of another type.
    ///
    /// # Safety
    ///
    /// As for [`Self::get`], and the caller marks the card of the address if
    /// `value` is an object.
    #[inline]
    pub unsafe fn set_unbarriered(self, i: usize, value: Value) -> usize {
        // SAFETY: the caller's contract.
        unsafe {
            if self.is_packed() {
                let [_, payload] = value.to_words();
                // The flags are dropped: only the mark of a caught panic that is a
                // string can be set here.
                assert!(
                    value.type_tag().raw() == self.tag.raw()
                        || value.is_null() && self.tag.is_object(),
                    "stored another type in a packed array"
                );
                let slot = self.payload(i);
                // Another thread that reads a pointer reads the object behind it.
                slot.store(payload, Ordering::Release);
                ::core::ptr::from_ref(slot).addr()
            } else {
                let slot = self.slots.add(i);
                (*slot).store_pub_unbarriered(value);
                slot.addr()
            }
        }
    }
}

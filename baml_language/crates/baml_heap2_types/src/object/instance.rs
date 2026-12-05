use std::{ffi::c_void, ptr, sync::atomic::AtomicU32};

use crate::{
    ClassObject, ObjectHeader, ObjectTail, SharedValue, ThinAccess, ThinPtr, TypeObject, TypeTag,
    align_up_16,
};

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct InstanceObject {
    pub(crate) header: ObjectHeader,
    pub type_args: u16,
    pub fields: u16,
    pub type_tag: TypeTag,
    pub class: ThinPtr<ClassObject>,
    /// Lazy identity hash/ID for map keys & identity comparison (fits in padding before `slots`).
    pub identity_id: AtomicU32,
    pub slots: [SharedValue],
}
const _: () = assert!(::core::mem::offset_of!(InstanceObject, type_args) == 2);
const _: () = assert!(::core::mem::offset_of!(InstanceObject, fields) == 4);
const _: () = assert!(::core::mem::offset_of!(InstanceObject, type_tag) == 8);
const _: () = assert!(::core::mem::offset_of!(InstanceObject, class) == 16);
const _: () = assert!(::core::mem::offset_of!(InstanceObject, identity_id) == 24);
const _: () = assert!(tail_offset_of!(InstanceObject, slots) == 32);

impl InstanceObject {
    pub const SLOTS_OFFSET: usize = tail_offset_of!(Self, slots);

    /// Total 16-byte-aligned allocation size in bytes for `total_slots` (`type_args + fields`).
    #[inline]
    pub const fn alloc_size(total_slots: usize) -> usize {
        Self::SLOTS_OFFSET + total_slots * ::core::mem::size_of::<SharedValue>()
    }

    /// Returns a mutable pointer to slot `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`InstanceObject`].
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn slots_ptr(ptr: *mut Self) -> *mut SharedValue {
        // SAFETY: caller's contract.
        unsafe { (&raw mut (*ptr).slots).cast::<SharedValue>() }
    }

    /// Returns a mutable pointer to slot `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`InstanceObject`].
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn slots_ptr_raw(ptr: *mut u8) -> *mut SharedValue {
        // SAFETY: caller's contract.
        unsafe { ptr.add(Self::SLOTS_OFFSET).cast::<SharedValue>() }
    }
}

// SAFETY: the slots are the type arguments, then the fields.
#[expect(unsafe_code)]
unsafe impl ObjectTail for InstanceObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.type_args) + u64::from(prefix.fields)
    }
}

impl<'h> crate::Ref<'h, InstanceObject> {
    /// The slot at `idx`: the type arguments come first, then the fields.
    ///
    /// # Safety
    ///
    /// `idx` is less than the number of slots the instance has.
    #[expect(unsafe_code)]
    pub const unsafe fn get_slot_unchecked(self, idx: usize) -> &'h SharedValue {
        // A wide pointer to the instance, so that where its slots start is
        // the compiler's answer. Where they start does not depend on how
        // many there are.
        let instance = ptr::slice_from_raw_parts(self.addr().as_ptr().cast::<SharedValue>(), 0)
            as *const InstanceObject;
        // SAFETY: by the caller's contract the slot is inside the instance.
        unsafe {
            &*(&raw const (*instance).slots)
                .cast::<SharedValue>()
                .add(idx)
        }
    }
}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct RustInstanceObject {
    pub(crate) header: ObjectHeader,
    pub type_args: u16,
    pub type_tag: TypeTag,
    pub class: ThinPtr<ClassObject>,
    pub payload: RustInstanceData,
    pub slots: [ThinPtr<TypeObject>],
}
const _: () = assert!(::core::mem::offset_of!(RustInstanceObject, type_args) == 2);
const _: () = assert!(::core::mem::offset_of!(RustInstanceObject, type_tag) == 8);
const _: () = assert!(::core::mem::offset_of!(RustInstanceObject, class) == 16);
const _: () = assert!(::core::mem::offset_of!(RustInstanceObject, payload) == 24);
const _: () = assert!(tail_offset_of!(RustInstanceObject, slots) == 40);

impl RustInstanceObject {
    pub const SLOTS_OFFSET: usize = tail_offset_of!(Self, slots);

    /// Total 16-byte-aligned allocation size in bytes for `type_args` type argument slots.
    #[inline]
    pub const fn alloc_size(type_args: usize) -> usize {
        align_up_16(Self::SLOTS_OFFSET + type_args * ::core::mem::size_of::<ThinPtr<TypeObject>>())
    }

    /// Returns a mutable pointer to type-argument slot `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`RustInstanceObject`].
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn slots_ptr(ptr: *mut Self) -> *mut ThinPtr<TypeObject> {
        // SAFETY: caller's contract.
        unsafe { (&raw mut (*ptr).slots).cast::<ThinPtr<TypeObject>>() }
    }

    /// Returns a mutable pointer to type-argument slot `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`RustInstanceObject`].
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn slots_ptr_raw(ptr: *mut u8) -> *mut ThinPtr<TypeObject> {
        // SAFETY: caller's contract.
        unsafe { ptr.add(Self::SLOTS_OFFSET).cast::<ThinPtr<TypeObject>>() }
    }
}

// SAFETY: the slots are the type arguments.
#[expect(unsafe_code)]
unsafe impl ObjectTail for RustInstanceObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.type_args)
    }
}

/// Opaque Rust-owned payload held inside a [`RustInstanceObject`], dropped
/// automatically when the owning object is entombed.
#[repr(C)]
pub struct RustInstanceData {
    pub data: *mut c_void,
    pub drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
}

// SAFETY: `RustInstanceData` is an opaque host handle moved/shared across BAML
// workers; ensuring thread safety of the underlying host value is the
// constructor's contract.
#[expect(unsafe_code)]
unsafe impl Send for RustInstanceData {}
// SAFETY: as above.
#[expect(unsafe_code)]
unsafe impl Sync for RustInstanceData {}

impl Drop for RustInstanceData {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        if let Some(drop_fn) = self.drop_fn
            && !self.data.is_null()
        {
            // SAFETY: `drop_fn` was paired with `data` at construction and
            // `Drop` runs once when the owning `RustInstanceObject` is entombed.
            unsafe { drop_fn(self.data) };
        }
    }
}

// Rust tests: where a slot is in memory cannot be observed from BAML.
#[cfg(test)]
mod tests {
    use std::{
        alloc::{Layout, alloc_zeroed, dealloc},
        mem,
        ptr::NonNull,
    };

    use super::InstanceObject;
    use crate::{Ref, Value};

    #[test]
    #[expect(unsafe_code)]
    fn slots_follow_the_header_tag_and_class() {
        const SLOTS: usize = 3;
        let layout = Layout::from_size_align(32 + 16 * SLOTS, 16).unwrap();
        // SAFETY: the layout has a non-zero size.
        let base = NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
        for index in 0..SLOTS {
            let word = u64::try_from(index).unwrap();
            // SAFETY: the slots start 32 bytes in, 16 bytes each, and the
            // words are those of an immediate.
            unsafe {
                base.add(32 + 16 * index)
                    .cast::<Value>()
                    .write(Value::from_words([word, word + 100]));
            }
        }
        // SAFETY: a `Ref` is a transparent wrapper of the address.
        let instance: Ref<'_, InstanceObject> = unsafe { mem::transmute(base) };
        for index in 0..SLOTS {
            let word = u64::try_from(index).unwrap();
            // SAFETY: the index is in bounds and nothing writes the slots.
            let slot = unsafe { instance.get_slot_unchecked(index) };
            assert_eq!(slot.get().to_words(), [word, word + 100]);
        }
        // SAFETY: allocated above with this layout, and no slot is borrowed.
        unsafe { dealloc(base.as_ptr(), layout) };
    }
}

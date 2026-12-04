use std::ptr;

use crate::{
    ClassObject, ObjectHeader, ObjectTail, SharedValue, ThinAccess, ThinPtr, TypeObject, TypeTag,
};

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct InstanceObject {
    pub(crate) header: ObjectHeader,
    pub type_args: u16,
    pub fields: u16,
    pub type_tag: TypeTag,
    pub class: ThinPtr<ClassObject>,
    pub slots: [SharedValue],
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

// SAFETY: the slots are the type arguments.
#[expect(unsafe_code)]
unsafe impl ObjectTail for RustInstanceObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.type_args)
    }
}

pub enum RustInstanceData {
    Todo,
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

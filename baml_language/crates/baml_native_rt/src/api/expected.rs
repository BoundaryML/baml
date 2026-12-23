//! The exact BAML type of a value, for what its Rust type leaves out.
//!
//! Rust sees a `T` or an interface as `Any`, so it cannot stop a function from
//! returning a string for a `T` that is `int`. Compiled BAML trusts its types,
//! so such a value is checked when it goes back.

use super::{BamlType, Roots};
use crate::{
    __glue::{self, RawVal},
    ffi,
};

/// The BAML type that a value is for, or nothing if that is not known.
#[derive(Clone, Copy)]
pub struct Expected {
    /// Index on the worker's root stack.
    slot: Option<usize>,
}

/// A part of a type, with the numbers that the runtime has for them.
#[derive(Clone, Copy)]
pub(super) enum Part {
    Item = 0,
    Key = 1,
    Value = 2,
    TupleItem = 3,
    Param = 4,
    Field = 5,
}

impl Expected {
    pub const UNKNOWN: Self = Self { slot: None };

    /// # Safety
    /// `ty` must be a live type or null.
    pub(super) unsafe fn new(roots: Roots, ty: RawVal) -> Self {
        Self {
            slot: (!ty.is_null()).then(|| unsafe { __glue::push_root_raw(roots.ctx, ty) }),
        }
    }

    /// The type of the object at `slot` of the worker's root stack.
    pub(super) unsafe fn of_object(roots: Roots, slot: usize) -> Self {
        let mut ty = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_type_of(roots.ctx, slot, &raw mut ty);
            Self::new(roots, ty)
        }
    }

    /// The type for a `T` inside this one. Nothing if `T` says enough.
    pub(super) unsafe fn part<T: BamlType>(self, roots: Roots, part: Part, index: usize) -> Self {
        let Some(slot) = self.slot.filter(|_| !T::EXACT) else {
            return Self::UNKNOWN;
        };
        let mut ty = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_type_part(roots.ctx, slot, part as u8, index, &raw mut ty);
            Self::new(roots, ty)
        }
    }

    /// The runtime's object for this type, which is that of a `T`.
    pub(super) unsafe fn type_object<T: BamlType>(self, roots: Roots) -> RawVal {
        match self.slot {
            Some(slot) if !T::EXACT => unsafe { __glue::get_root_raw(roots.ctx, slot) },
            _ => unsafe { T::type_object(roots.ctx) },
        }
    }

    /// Panics unless the `T` at `slot` of the worker's root stack fits.
    pub(super) unsafe fn check<T: BamlType>(self, roots: Roots, slot: usize) {
        let Some(ty) = self.slot.filter(|_| !T::EXACT) else {
            return;
        };
        unsafe {
            if ffi::baml_native_rt_value_is_type(roots.ctx, slot, ty) == 0 {
                let wanted = __glue::type_display(roots.ctx, ty);
                let found = Self::of_object(roots, slot).slot;
                let found =
                    found.map_or_else(String::new, |ty| __glue::type_display(roots.ctx, ty));
                panic!("Rust gave BAML a value of type `{found}` where it needs `{wanted}`");
            }
        }
    }

    /// The type's place on the worker's root stack, as the runtime takes it.
    pub(super) fn slot_or_none(self) -> usize {
        self.slot.unwrap_or(usize::MAX)
    }
}

//! Permanently-live, properly-headered heap singletons owned by [`crate::Heap`].
//!
//! Provides canonical singleton objects:
//! - [`Sentinels::empty_array_storage`]: 0-capacity [`ArrayStorageObject`]
//! - [`Sentinels::empty_map_entries`]: 0-capacity [`MapEntriesObject`]
//! - Primitive & unknown [`TypeObject`]s (`unknown_type`, `null_type`, `bool_type`,
//!   `int_type`, `float_type`, `string_type`, `uint8array_type`, `bigint_type`, `type_type`)
//!
//! All live inside a dedicated [`PackageArena`] outside the Cheney
//! semi-spaces, so GC never moves or collects them while the [`crate::Heap`]
//! is alive, and [`Drop`] releases the backing arena cleanly.

use baml_type::RealizedTy;
use bex2_heap_types::{
    ArrayStorageObject, MapEntriesObject, ObjectLayout, PackageArena, SmallStringObject, ThinPtr,
    TruncatedTypeTag, TypeObject, write_header,
};

use crate::{
    ArenaAlloc,
    layout::{array_storage_alloc_size, map_entries_alloc_size, prefix_mut, thin_from_raw},
    package_arena::{PackageArenaBuilder, PackageArenaSizer},
};

/// Permanently-live singleton objects allocated in a dedicated [`PackageArena`].
pub struct Sentinels {
    arena: ThinPtr<PackageArena>,
    /// Valid 0-capacity [`ArrayStorageObject`] shared by all empty [`bex2_heap_types::ArrayObject`]s.
    pub empty_array_storage: ThinPtr<ArrayStorageObject>,
    /// Valid 0-capacity [`MapEntriesObject`] shared by all empty [`bex2_heap_types::MapObject`]s.
    pub empty_map_entries: ThinPtr<MapEntriesObject>,
    /// Valid [`TypeObject`] representing `unknown` (`RealizedTy::Unknown`).
    pub unknown_type: ThinPtr<TypeObject>,
    /// Valid [`TypeObject`] representing `null` (`RealizedTy::Null`).
    pub null_type: ThinPtr<TypeObject>,
    /// Valid [`TypeObject`] representing `bool` (`RealizedTy::Bool`).
    pub bool_type: ThinPtr<TypeObject>,
    /// Valid [`TypeObject`] representing `int` (`RealizedTy::Int`).
    pub int_type: ThinPtr<TypeObject>,
    /// Valid [`TypeObject`] representing `float` (`RealizedTy::Float`).
    pub float_type: ThinPtr<TypeObject>,
    /// Valid [`TypeObject`] representing `string` (`RealizedTy::String`).
    pub string_type: ThinPtr<TypeObject>,
    /// Valid [`TypeObject`] representing `uint8array` (`RealizedTy::Uint8Array`).
    pub uint8array_type: ThinPtr<TypeObject>,
    /// Valid [`TypeObject`] representing `bigint` (`RealizedTy::Bigint`).
    pub bigint_type: ThinPtr<TypeObject>,
    /// Valid [`TypeObject`] representing `type` (`RealizedTy::Type`).
    pub type_type: ThinPtr<TypeObject>,
    /// Pre-allocated immortal `"panic: StackOverflow"` [`SmallStringObject`] so
    /// throwing `StackOverflow` on an overflowed stack performs zero allocations.
    pub stack_overflow_string: ThinPtr<SmallStringObject>,
}

// SAFETY: Every sentinel object is immutable for the lifetime of `Sentinels`
// (0-capacity storage/entries have no mutable slots, and `TypeObject` is read-only).
unsafe impl Send for Sentinels {}
unsafe impl Sync for Sentinels {}

impl Sentinels {
    /// Allocates a new immutable set of sentinel singletons in a fresh [`PackageArena`].
    pub fn new() -> Self {
        let arr_size = array_storage_alloc_size(0);
        let map_size = map_entries_alloc_size(0);

        let mut sizer = PackageArenaSizer::new();
        sizer.alloc_unsized_object::<ArrayStorageObject>(arr_size);
        sizer.alloc_unsized_object::<MapEntriesObject>(map_size);
        for _ in 0..9 {
            sizer.alloc_value::<TypeObject>();
        }
        sizer.alloc_value::<SmallStringObject>();

        let mut builder = PackageArenaBuilder::new(sizer.capacity());

        // 1. 0-capacity ArrayStorageObject
        let arr_raw = builder.reserve_unsized_slot(arr_size).as_ptr();
        let arr_prefix = prefix_mut!(arr_raw, ArrayStorageObject);
        let empty_array_storage = unsafe {
            write_header(arr_raw, ObjectLayout::ArrayStorage);
            (&raw mut (*arr_prefix).elem_tag).write(TruncatedTypeTag::NULL);
            (&raw mut (*arr_prefix).capacity).write(0);
            thin_from_raw::<ArrayStorageObject>(arr_raw)
        };

        // 2. 0-capacity MapEntriesObject
        let map_raw = builder.reserve_unsized_slot(map_size).as_ptr();
        let map_prefix = prefix_mut!(map_raw, MapEntriesObject);
        let empty_map_entries = unsafe {
            write_header(map_raw, ObjectLayout::MapEntries);
            (&raw mut (*map_prefix).capacity).write(0);
            thin_from_raw::<MapEntriesObject>(map_raw)
        };

        // 3. Permanent primitive & unknown TypeObjects
        let unknown_type = builder.write_object(TypeObject::new(None, RealizedTy::Unknown));
        let null_type = builder.write_object(TypeObject::new(None, RealizedTy::Null));
        let bool_type = builder.write_object(TypeObject::new(None, RealizedTy::Bool));
        let int_type = builder.write_object(TypeObject::new(None, RealizedTy::Int));
        let float_type = builder.write_object(TypeObject::new(None, RealizedTy::Float));
        let string_type = builder.write_object(TypeObject::new(None, RealizedTy::String));
        let uint8array_type = builder.write_object(TypeObject::new(None, RealizedTy::Uint8Array));
        let bigint_type = builder.write_object(TypeObject::new(None, RealizedTy::Bigint));
        let type_type = builder.write_object(TypeObject::new(None, RealizedTy::Type));
        let stack_overflow_string = builder.write_object(
            SmallStringObject::new("panic: StackOverflow")
                .expect("StackOverflow message fits in SmallStringObject"),
        );

        let arena = builder.finish();

        Self {
            arena,
            empty_array_storage,
            empty_map_entries,
            unknown_type,
            null_type,
            bool_type,
            int_type,
            float_type,
            string_type,
            uint8array_type,
            bigint_type,
            type_type,
            stack_overflow_string,
        }
    }

    /// Returns the backing [`PackageArena`] pointer holding these sentinels.
    #[inline]
    pub const fn arena(&self) -> ThinPtr<PackageArena> {
        self.arena
    }
}

impl Default for Sentinels {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Sentinels {
    fn drop(&mut self) {
        unsafe { PackageArena::release(self.arena) };
    }
}

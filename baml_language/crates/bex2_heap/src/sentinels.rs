use baml_type::RealizedTy;
use bex2_heap_types::{
    ArrayStorageObject, MapEntriesObject, ObjectLayout, PackageArena, ThinPtr, TypeObject,
    write_header,
};

use crate::{
    ArenaAlloc,
    layout::{array_storage_alloc_size, map_entries_alloc_size, prefix_mut, thin_from_raw},
    package_arena::{PackageArenaBuilder, PackageArenaSizer},
};

pub struct Sentinels {
    arena: ThinPtr<PackageArena>,
    pub empty_array_storage: ThinPtr<ArrayStorageObject>,
    pub empty_map_entries: ThinPtr<MapEntriesObject>,
    pub unknown_type: ThinPtr<TypeObject>,
    pub null_type: ThinPtr<TypeObject>,
    pub bool_type: ThinPtr<TypeObject>,
    pub int_type: ThinPtr<TypeObject>,
    pub float_type: ThinPtr<TypeObject>,
    pub string_type: ThinPtr<TypeObject>,
    pub uint8array_type: ThinPtr<TypeObject>,
    pub bigint_type: ThinPtr<TypeObject>,
    pub type_type: ThinPtr<TypeObject>,
}

// SAFETY: Every sentinel object is immutable for the lifetime of `Sentinels`
// (0-capacity storage/entries have no mutable slots, and `TypeObject` is read-only).
unsafe impl Send for Sentinels {}
unsafe impl Sync for Sentinels {}

impl Sentinels {
    pub fn new() -> Self {
        let arr_size = array_storage_alloc_size(0);
        let map_size = map_entries_alloc_size(0);

        let mut sizer = PackageArenaSizer::new();
        sizer.alloc_unsized_object::<ArrayStorageObject>(arr_size);
        sizer.alloc_unsized_object::<MapEntriesObject>(map_size);
        for _ in 0..9 {
            sizer.alloc_value::<TypeObject>();
        }

        let mut builder = PackageArenaBuilder::new(sizer.capacity());

        let arr_raw = builder.reserve_unsized_slot(arr_size).as_ptr();
        let arr_prefix = prefix_mut!(arr_raw, ArrayStorageObject);
        let empty_array_storage = unsafe {
            write_header(arr_raw, ObjectLayout::ArrayStorage);
            (&raw mut (*arr_prefix).capacity).write(0);
            thin_from_raw::<ArrayStorageObject>(arr_raw)
        };

        let map_raw = builder.reserve_unsized_slot(map_size).as_ptr();
        let map_prefix = prefix_mut!(map_raw, MapEntriesObject);
        let empty_map_entries = unsafe {
            write_header(map_raw, ObjectLayout::MapEntries);
            (&raw mut (*map_prefix).capacity).write(0);
            thin_from_raw::<MapEntriesObject>(map_raw)
        };

        let unknown_type = builder.write_object(TypeObject::new(None, RealizedTy::Unknown));
        let null_type = builder.write_object(TypeObject::new(None, RealizedTy::Null));
        let bool_type = builder.write_object(TypeObject::new(None, RealizedTy::Bool));
        let int_type = builder.write_object(TypeObject::new(None, RealizedTy::Int));
        let float_type = builder.write_object(TypeObject::new(None, RealizedTy::Float));
        let string_type = builder.write_object(TypeObject::new(None, RealizedTy::String));
        let uint8array_type = builder.write_object(TypeObject::new(None, RealizedTy::Uint8Array));
        let bigint_type = builder.write_object(TypeObject::new(None, RealizedTy::Bigint));
        let type_type = builder.write_object(TypeObject::new(None, RealizedTy::Type));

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
        }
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

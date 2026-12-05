//! Shared two-space Cheney garbage-collected heap, lock-free TLAB carving,
//! Stop-The-World [`SafepointCoordinator`], [`Mutator`] handle, [`Sentinels`],
//! and [`PackageArenaBuilder`] built cleanly on top of `bex2_heap_types`.
//!
//! Depends ONLY on `bex2_heap_types` and `baml_type`.

#![allow(unsafe_code, clippy::cast_ptr_alignment, clippy::missing_safety_doc)]

pub mod arena_builder;
pub mod collector;
pub mod heap;
pub mod layout;
pub mod safepoint;
pub mod sentinels;
pub mod space;
pub mod stack_maps;

pub use arena_builder::{PackageArenaBuilder, PackageArenaSizer};
pub use collector::{
    CleanupInstance, CollectOutcome, ExtraRootVisitorFn, MutatorRootSet, PendingEntombs,
    RootVisitor, StopTheWorldRoots, collect_stop_the_world, object_byte_size,
};
pub use heap::{
    DEFAULT_TLAB_SIZE, EXTERNAL_BYTES_GC_THRESHOLD, Heap, INITIAL_SPACE_SIZE, MAX_TLAB_SIZE,
    MIN_TLAB_SIZE, OVERSIZED_ALLOC_THRESHOLD, OWNED_GC_THRESHOLD, RegisteredArena, SPACE_PER_LIVE,
    compute_tlab_size,
};
pub use layout::{
    ARRAY_STORAGE_DATA_OFFSET, BIGINT_LIMBS_OFFSET, BOUND_METHOD_TYPE_ARGS_OFFSET,
    CLASS_FIELDS_OFFSET, CLOSURE_CAPTURES_OFFSET, ENUM_VARIANTS_OFFSET, HOST_CLOSURE_PARAMS_OFFSET,
    IMPL_RULE_TABLE_RULES_OFFSET, INSTANCE_SLOTS_OFFSET, INTERFACE_METHODS_OFFSET,
    MAP_ENTRIES_RECORDS_OFFSET, MAP_INDEX_SLOTS_OFFSET, REALIZED_FUNCTION_TYPE_ARGS_OFFSET,
    RUST_INSTANCE_SLOTS_OFFSET, TUPLE_DATA_OFFSET, VALUE_ALIGN, WORD_SIZE, align_up_16,
    array_storage_alloc_size, bigint_alloc_size, bound_method_alloc_size, checked_align_up_16,
    class_alloc_size, closure_alloc_size, enum_alloc_size, host_closure_alloc_size,
    impl_rule_table_alloc_size, instance_alloc_size, instance_to_value, interface_alloc_size,
    map_entries_alloc_size, map_entries_hashes_offset, map_entries_hashes_ptr,
    map_index_alloc_size, read_string_bytes, read_string_object_str, read_string_str,
    realized_function_alloc_size, rust_instance_alloc_size, rust_instance_to_value,
    truncate_class_tag, truncate_enum_tag, tuple_alloc_size,
};
pub use safepoint::{
    CleanupCallback, CollectReport, GcStats, IdleGuard, MUTATOR_ANCHOR_HEAD_OFFSET,
    MUTATOR_HEADER_SIZE, MUTATOR_STACK_LIMIT_OFFSET, MUTATOR_TLAB_BUMP_OFFSET,
    MUTATOR_TLAB_LIMIT_OFFSET, Mutator, MutatorExt, MutatorHeader, NativeGuard, OnGcCompleteHook,
    SAFEPOINT_AT_SAFEPOINT, SAFEPOINT_IDLE, SAFEPOINT_IN_NATIVE, SAFEPOINT_RUNNING,
    SAFEPOINT_STW_HOLD, SafepointCoordinator,
};
pub use sentinels::Sentinels;
pub use space::{LINEAR_GROWTH_THRESHOLD, ONE_MIB, Space, next_space_size_for, os_page_size};
pub use stack_maps::{
    ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
    ANCHOR_SEGMENT_SIZE, ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET, AnchorSegment,
    ROOT_IS_VALUE, STACK_MAP_VALUE, StackMapFunc, StackMapSite, StackMaps,
};

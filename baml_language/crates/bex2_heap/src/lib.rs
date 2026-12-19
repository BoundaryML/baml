//! Shared STW Generational Immix (`GenImmix`) + Large Object Space (LOS) +
//! 512-byte Conditional Card Table garbage-collected heap, lock-free Nursery
//! TLAB carving, Stop-The-World [`SafepointCoordinator`], zero-cost proofs
//! ([`NoGc`], [`StwGuard`], [`ImmediateValue`]), [`Mutator`]
//! handle, [`Sentinels`], and [`PackageArenaBuilder`] built cleanly on top of
//! `bex2_heap_types`.
//!
//! Depends ONLY on `bex2_heap_types` and `baml_type`.

#![allow(unsafe_code, clippy::cast_ptr_alignment, clippy::missing_safety_doc)]

pub mod addr;
pub mod card_table;
pub mod clock;
pub mod collector;
pub mod frames;
pub mod heap;
pub mod immix;
pub mod large_object_space;
pub mod layout;
pub mod package_arena;
mod par;
pub mod proofs;
pub mod safepoint;
pub mod sentinels;
pub mod space;
pub mod stack_maps;
pub mod va_arena;

pub use addr::{AddrRange, HeapAddr, HeapRegion};
pub use card_table::{CARD_CLEAN, CARD_DIRTY, CARD_SHIFT, CARD_SIZE, CardTable};
pub use clock::{
    BARRIER_COUNTS, GcStatsSinkFn, MonotonicClockFn, monotonic_ns, set_gc_stats_sink,
    set_monotonic_clock,
};
pub use collector::{
    CollectOutcome, ExtraRootVisitorFn, ExtraStackMapRootVisitorFn, GcMode, MutatorRootSet,
    PendingEntombs, RootVisitor, StopTheWorldRoots, UserDrops, collect_stop_the_world,
    collect_stop_the_world_with_mode, object_byte_size, walk_compiled_segment,
};
pub use frames::{
    FRAME_ALIGN, FRAME_SITE_OFFSET, FrameSlot, INVALID_SITE_ID, MAX_FRAME_SIZE, RunningStack,
    RunningStackFn, SITE_ENTRY_WORDS, SITE_TABLE_HEADER_WORDS, SITE_TABLE_VERSION, SLOT_VALUE_BIT,
    SiteDesc, SiteHeader, SiteInfo, SiteRegistry, SiteTable, SiteTableError, SlotKind,
    encode_site_table, lookup_site, register_module_sites, register_module_sites_raw,
    register_module_sites_raw_counted, running_stack_fn, set_running_stack_fn, site_registry,
    unregister_module_sites, walk_frame_stack, walk_frame_stack_in,
};
pub use heap::{
    DEFAULT_TLAB_SIZE, EXTERNAL_BYTES_GC_THRESHOLD, FinalizerQueue, Heap, INITIAL_SPACE_SIZE,
    MAX_TLAB_SIZE, MIN_TLAB_SIZE, NURSERY_PROMOTION_MINOR_CYCLES, NURSERY_SLOT_COUNT,
    OVERSIZED_ALLOC_THRESHOLD, OWNED_GC_THRESHOLD, PendingFinalizer, RegisteredArena,
    SPACE_PER_LIVE, compute_tlab_size, is_droppable_layout, is_noscan_layout,
};
pub use immix::{
    BlockState, DEFRAG_BUDGET_BYTES, DEFRAG_LIVE_THRESHOLD, IMMIX_BLOCK_SHIFT, IMMIX_BLOCK_SIZE,
    IMMIX_LINE_SHIFT, IMMIX_LINE_SIZE, ImmixBlockMeta, ImmixSpace, LINES_PER_BLOCK,
};
pub use large_object_space::{LARGE_OBJECT_THRESHOLD, LargeObjectEntry, LargeObjectSpace};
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
pub use package_arena::{
    ARENA_DATA_MAX_ALIGN, ArenaAlloc, ArenaCapacity, ImageSections, PackageArenaBuilder,
    PackageArenaSizer,
};
pub use proofs::{ImmediateValue, NoGc, StwGuard};
pub use safepoint::{
    CollectReport, GcStats, IdleGuard, MUTATOR_ANCHOR_HEAD_OFFSET, MUTATOR_BARRIER_COUNTS_OFFSET,
    MUTATOR_CARD_TABLE_BIAS_OFFSET, MUTATOR_HEADER_SIZE, MUTATOR_STACK_LIMIT_OFFSET,
    MUTATOR_TLAB_BUMP_OFFSET, MUTATOR_TLAB_LIMIT_OFFSET, Mutator, MutatorExt, MutatorHeader,
    NativeGuard, OnFinalizersEnqueuedFn, OnGcCompleteHook, SAFEPOINT_AT_SAFEPOINT, SAFEPOINT_IDLE,
    SAFEPOINT_IN_NATIVE, SAFEPOINT_RUNNING, SAFEPOINT_STW_HOLD, SafepointCoordinator,
};
pub use sentinels::Sentinels;
pub use space::{LINEAR_GROWTH_THRESHOLD, ONE_MIB, Space, next_space_size_for, os_page_size};
pub use stack_maps::{
    ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
    ANCHOR_SEGMENT_SIZE, ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET, AnchorSegment,
    ROOT_IS_VALUE, STACK_MAP_VALUE, StackMapFunc, StackMapSite, StackMaps,
};
pub use va_arena::{
    DEFAULT_WASM_MAX_HEAP_BYTES, GrowOnlyRegions, HEAP_BASE_ALIGN, HeapVaLayout, LosBacking,
    MIN_MAX_HEAP_BYTES, OldGenBacking, REGION_ALIGN, VaReservation, WASM_PAGE_SIZE, max_heap_bytes,
    set_max_heap_bytes, split_heap_budget,
};

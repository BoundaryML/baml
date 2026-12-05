//! Shared two-space Cheney garbage-collected heap, lock-free `AllocationBuffer`
//! carving, Stop-The-World `SafepointCoordinator`, and `OSWorker` execution handle.
//!
//! Depends ONLY on `baml_heap2_types`.

#![allow(unsafe_code, clippy::cast_ptr_alignment, clippy::missing_safety_doc)]

pub mod collector;
pub mod heap;
pub mod safepoint;
pub mod space;
pub mod stack_maps;

pub use collector::{
    ExtraRootVisitorFn, PendingFinalizers, RootVisitor, StopTheWorldRoots, WorkerRootSet,
    collect_stop_the_world, layout_to_tag, object_byte_size,
};
pub use heap::{
    DEFAULT_ALLOCATION_BUFFER_SIZE, EXTERNAL_BYTES_GC_THRESHOLD, Heap, INITIAL_SPACE_SIZE,
    MAX_ALLOCATION_BUFFER_SIZE, MIN_ALLOCATION_BUFFER_SIZE, OVERSIZED_ALLOC_THRESHOLD,
    OWNED_GC_THRESHOLD, SPACE_PER_LIVE, compute_allocation_buffer_size,
};
pub use safepoint::{
    GcStats, OSWorker, OnGcCompleteHook, Runtime, SafepointCoordinator, read_string_bytes,
    read_string_str,
};
pub use space::{LINEAR_GROWTH_THRESHOLD, ONE_MIB, Space, next_space_size_for, os_page_size};
pub use stack_maps::{StackMapFunc, StackMapSite, StackMaps};

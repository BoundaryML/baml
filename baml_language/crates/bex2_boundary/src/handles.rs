//! Handles: values that cross as numbers (function values, futures,
//! instances of opaque classes).
//!
//! **Seam (frozen for phase 1).** Track C owns this file; track B's outer
//! half calls `pin`/`unpin` (bytes accepted before a release keep the slot),
//! `release` and `len`; the codec calls `issue` and `resolve`.
//!
//! Rooting: the table's values are roots of every collection through a
//! visitor the library registers with
//! `Runtime::safepoint.add_extra_root_visitor` (public API, no change in
//! the collector). Ids carry the library tag, a per-slot counter and the
//! slot index (README, "Handles"); the old `handles.rs` is the reference.
//!
//! Phase 0 issues no handles: the skeleton's signatures carry none.

use bex2_heap_types::Value;

use crate::program::Ty;

/// Where a handle's value came from, for the "issued under this type"
/// check of function values and futures.
#[derive(Clone, Debug)]
pub enum Origin {
    /// An opaque object: any parameter of its class accepts it.
    Object,
    /// A function value or future, issued under this declared type.
    Typed(Ty),
}

/// Handles named in accepted bytes, pinned until those bytes are read or
/// dropped. Dropping it unpins.
#[derive(Default)]
pub struct Pinned {
    pub ids: Vec<u64>,
}

#[derive(Default)]
pub struct HandleTable {
    _private: (),
}

impl HandleTable {
    pub fn new(_library_tag: u16) -> Self {
        Self::default()
    }

    /// A new handle for `value` (rooted by the table from now on).
    pub fn issue(&self, _value: Value, _origin: Origin) -> Result<u64, String> {
        Err("handles are not in the phase 0 skeleton".to_string())
    }

    /// The value behind `id`, if it is live and was not released.
    pub fn resolve(&self, _id: u64) -> Option<(Value, Origin)> {
        None
    }

    /// Releases `id` for the host. False for an unknown or released id.
    pub fn release(&self, _id: u64) -> bool {
        false
    }

    /// Pins every id in `ids` that is live; the returned guard unpins.
    pub fn pin(&self, ids: &[u64]) -> Pinned {
        Pinned { ids: ids.to_vec() }
    }

    /// Live slots (for `baml_lib_stats`).
    pub fn len(&self) -> usize {
        0
    }

    pub fn is_empty(&self) -> bool {
        true
    }

    /// Visits every rooted value (called from the collector's root visitor).
    pub fn visit_roots(&self, _visit: &mut dyn FnMut(*mut Value)) {}
}

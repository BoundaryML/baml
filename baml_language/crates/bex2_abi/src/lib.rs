//! C-ABI runtime structures, pinned byte offsets, Borsh static program metadata,
//! and the shared [`Runtime`] / [`OSWorker`] types layered cleanly on top of
//! `bex2_heap_types` and `bex2_heap`.

#![allow(unsafe_code, clippy::cast_ptr_alignment, clippy::missing_safety_doc)]

pub mod abi;
pub mod exceptions;
pub mod layout;
pub mod static_meta;
pub mod worker;

pub use abi::*;
pub use exceptions::*;
pub use layout::*;
pub use static_meta::*;
pub use worker::*;

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Process-wide monotonic counter for 64-bit object identity IDs
/// (`ClosureObject::identity_id`, `RustInstanceObject::identity_id`).
static NEXT_OBJECT_IDENTITY_ID_U64: AtomicU64 = AtomicU64::new(1);

/// Process-wide monotonic counter for 32-bit object identity IDs
/// (`FutureObject::identity_id`).
static NEXT_OBJECT_IDENTITY_ID_U32: AtomicU32 = AtomicU32::new(1);

/// Allocates the next non-zero 64-bit object identity ID.
#[inline]
pub fn next_object_identity_id() -> u64 {
    loop {
        let id = NEXT_OBJECT_IDENTITY_ID_U64.fetch_add(1, Ordering::Relaxed);
        if id != 0 {
            return id;
        }
    }
}

/// Allocates the next non-zero 32-bit object identity ID.
#[inline]
pub fn next_object_identity_id_u32() -> u32 {
    loop {
        let id = NEXT_OBJECT_IDENTITY_ID_U32.fetch_add(1, Ordering::Relaxed);
        if id != 0 {
            return id;
        }
    }
}

/// Returns a stable non-zero 64-bit identity ID for `slot`, lazily assigning one
/// via CAS on first access so concurrent readers always observe the same ID.
#[inline]
pub fn lazy_object_identity_id(slot: &AtomicU64) -> u64 {
    let existing = slot.load(Ordering::Acquire);
    if existing != 0 {
        return existing;
    }
    let fresh = next_object_identity_id();
    match slot.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => fresh,
        Err(winner) => winner,
    }
}

/// Returns a stable non-zero 32-bit identity ID for `slot`, lazily assigning one
/// via CAS on first access so concurrent readers always observe the same ID.
#[inline]
pub fn lazy_object_identity_id_u32(slot: &AtomicU32) -> u32 {
    let existing = slot.load(Ordering::Acquire);
    if existing != 0 {
        return existing;
    }
    let fresh = next_object_identity_id_u32();
    match slot.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => fresh,
        Err(winner) => winner,
    }
}

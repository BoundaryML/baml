#![allow(unsafe_code, clippy::cast_ptr_alignment, clippy::missing_safety_doc)]

pub mod abi;
pub mod boundary_manifest;
pub mod describe;
pub mod exceptions;
pub mod image;
pub mod layout;
pub mod program_descriptor;
pub mod runtime_imports;
pub mod runtime_symbols;
pub mod scion;
pub mod static_meta;
pub mod sysops;
pub mod worker;

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

pub use abi::*;
pub use bex2_heap_types::site_table;
pub use describe::*;
pub use exceptions::*;
pub use image::*;
pub use layout::*;
pub use program_descriptor::*;
pub use runtime_symbols::*;
pub use scion::*;
pub use static_meta::*;
pub use sysops::*;
pub use worker::*;

static NEXT_OBJECT_IDENTITY_ID_U64: AtomicU64 = AtomicU64::new(1);
static NEXT_OBJECT_IDENTITY_ID_U32: AtomicU32 = AtomicU32::new(1);

#[inline]
pub fn lazy_object_identity_id(slot: &AtomicU64) -> u64 {
    let existing = slot.load(Ordering::Acquire);
    if existing != 0 {
        return existing;
    }
    let fresh = loop {
        let id = NEXT_OBJECT_IDENTITY_ID_U64.fetch_add(1, Ordering::Relaxed);
        if id != 0 {
            break id;
        }
    };
    match slot.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => fresh,
        Err(winner) => winner,
    }
}

#[inline]
pub fn lazy_object_identity_id_u32(slot: &AtomicU32) -> u32 {
    let existing = slot.load(Ordering::Acquire);
    if existing != 0 {
        return existing;
    }
    let fresh = loop {
        let id = NEXT_OBJECT_IDENTITY_ID_U32.fetch_add(1, Ordering::Relaxed);
        if id != 0 {
            break id;
        }
    };
    match slot.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => fresh,
        Err(winner) => winner,
    }
}

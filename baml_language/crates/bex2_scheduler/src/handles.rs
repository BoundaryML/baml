//! Reading arguments of the C interface.

use std::{ptr, ptr::NonNull, sync::Arc};

use bex2_abi::{value_as_raw_ptr, value_layout};
use bex2_heap_types::{BigIntObject, Object, ObjectLayout, RustInstanceObject, ThinPtr, Value};

use crate::sync::{ChannelInner, PermitDropGuard, Ticket, array_elements};

#[inline]
unsafe fn extract_rust_payload_ptr<T: Send + Sync + 'static>(
    obj: ThinPtr<Object>,
    expected_vtable: &'static bex2_heap_types::RustPayloadVTable,
) -> Option<*const T> {
    if unsafe { obj.as_ref() }.layout() != ObjectLayout::RustInstance {
        return None;
    }
    let payload = unsafe { obj.cast::<RustInstanceObject>().as_ref() }.payload();
    let vtable = payload.vtable()?;
    if !ptr::eq(vtable, expected_vtable) && (vtable.type_id)() != std::any::TypeId::of::<T>() {
        return None;
    }
    let raw = payload.data().cast::<T>().cast_const();
    (!raw.is_null()).then_some(raw)
}

/// Borrows `&T` directly out of a [`RustInstanceObject`] without touching `Arc` refcounts.
///
/// # Safety
/// Caller must ensure `val` remains live for `'a`.
#[inline]
pub unsafe fn extract_rust_handle_ref<'a, T: Send + Sync + 'static>(
    val: Value,
    expected_vtable: &'static bex2_heap_types::RustPayloadVTable,
) -> Option<&'a T> {
    let raw = unsafe { extract_rust_payload_ptr::<T>(val.as_ptr()?, expected_vtable)? };
    Some(unsafe { &*raw })
}

pub fn extract_rust_handle_arc<T: Send + Sync + 'static>(val: Value) -> Option<Arc<T>> {
    let raw = unsafe {
        extract_rust_payload_ptr::<T>(val.as_ptr()?, bex2_heap_types::arc_payload_vtable::<T>())?
    };
    unsafe {
        Arc::increment_strong_count(raw);
        Some(Arc::from_raw(raw))
    }
}

pub(crate) unsafe fn extract_channel_from_raw(raw: usize) -> Option<Arc<ChannelInner>> {
    let obj = unsafe { ThinPtr::<Object>::from_addr(NonNull::new(raw as *mut ())?) };
    let data = unsafe {
        extract_rust_payload_ptr::<ChannelInner>(
            obj,
            bex2_heap_types::arc_payload_vtable_traced::<ChannelInner>(),
        )?
    };
    unsafe {
        Arc::increment_strong_count(data);
        Some(Arc::from_raw(data))
    }
}

/// The ticket of a `Permit`.
pub(crate) fn extract_permit_ticket(val: Value) -> Option<Arc<Ticket>> {
    extract_rust_handle_arc::<PermitDropGuard>(val).map(|guard| Arc::clone(&guard.ticket))
}

/// [`extract_rust_handle_arc`] of each element of a BAML array.
pub(crate) fn extract_rust_handle_arcs<T: Send + Sync + 'static>(array: Value) -> Vec<Arc<T>> {
    // SAFETY: nothing here allocates on the heap.
    unsafe { array_elements(array) }
        .filter_map(extract_rust_handle_arc)
        .collect()
}

/// Converts a BAML `bigint` (two's-complement limbs) or `int` nanosecond duration
/// into `u64` nanoseconds (negative or zero -> `0`, overflow -> `u64::MAX`).
pub fn extract_delay_nanos(val: Value) -> u64 {
    if let Some(n) = val.as_int() {
        return if n <= 0 { 0 } else { n as u64 };
    }
    if unsafe { value_layout(val) } == Some(ObjectLayout::BigInt)
        && let Some(obj) = val.as_ptr()
    {
        let bi = unsafe { obj.cast::<BigIntObject>().as_ref() };
        let limbs = bi.limbs();
        if limbs.is_empty() {
            return 0;
        }
        if (limbs[limbs.len() - 1] >> 63) != 0 {
            return 0;
        }
        return match limbs {
            [lo] => *lo,
            [lo, 0] => *lo,
            _ => u64::MAX,
        };
    }
    0
}

#[inline]
pub(crate) fn extract_type_ptr(val: Value) -> Option<ThinPtr<bex2_heap_types::TypeObject>> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::Type) {
        return None;
    }
    let raw = value_as_raw_ptr(val);
    NonNull::new(raw.cast()).map(|nn| unsafe { ThinPtr::from_addr(nn) })
}

// The offsets and sizes here are what compiled code is given, and they are
// asserted as numbers: a pointer is 8 bytes, and the flags of a value header
// are in the top byte of its word.
#[cfg(not(all(target_pointer_width = "64", target_endian = "little")))]
compile_error!("the heap layouts are for 64-bit little-endian targets");

mod arena;
mod bake;
mod definition;
mod fixup;
mod object;
mod ptr;
mod shared_value;
mod type_desc;
mod type_tag;
mod value;

pub use arena::*;
pub use bake::*;
pub use definition::*;
pub use fixup::*;
pub use object::*;
pub use ptr::*;
pub use shared_value::*;
pub use type_desc::*;
pub use type_tag::*;
pub use value::*;

/// Log2 of the generational GC card byte coverage (`1 << 9 == 512` bytes per card).
pub const CARD_SHIFT: usize = 9;

/// Byte value indicating at least one slot in the 512B card may point into Nursery
/// (dirty = `0x00` convention).
pub const CARD_DIRTY: u8 = 0x00;

/// Conditionally marks the 512B generational GC card covering `addr` dirty using
/// relaxed atomic byte operations (race-free under concurrent mutators and
/// avoiding MESI write-invalidation storms on already-dirty cards).
///
/// # Safety
///
/// `card_table_bias.wrapping_add(addr >> CARD_SHIFT)` must point to a valid,
/// committed byte inside the heap's card table.
#[inline]
#[expect(unsafe_code)]
pub unsafe fn dirty_card_atomic(card_table_bias: *mut u8, addr: usize) {
    let ptr = card_table_bias.wrapping_add(addr >> CARD_SHIFT);
    // SAFETY: caller guarantees `ptr` points to a committed card-table byte.
    let atom = unsafe { ::core::sync::atomic::AtomicU8::from_ptr(ptr) };
    if atom.load(::core::sync::atomic::Ordering::Relaxed) != CARD_DIRTY {
        atom.store(CARD_DIRTY, ::core::sync::atomic::Ordering::Relaxed);
    }
}

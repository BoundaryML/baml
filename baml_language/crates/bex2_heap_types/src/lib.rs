// The offsets and sizes here are what compiled code is given, and they are
// asserted as numbers that hold for 32- and 64-bit targets alike: every
// pointer-sized field is an 8-byte ABI slot (`AbiPtr`, `AbiMutPtr`, `AbiUsize`,
// `AbiAtomicPtr`, `AbiArc`, etc., with the pointer in the low half), and
// the flags of a value header are in the top byte of its word.
#[cfg(not(target_endian = "little"))]
compile_error!("the heap layouts are for little-endian targets");
#[cfg(not(any(target_pointer_width = "32", target_pointer_width = "64")))]
compile_error!("the heap layouts are for 32- and 64-bit targets");

mod abi_slot;
mod arena;
mod bake;
mod definition;
mod fixup;
mod object;
mod ptr;
mod root_visitor;
mod shared_value;
pub mod site_table;
mod type_desc;
mod type_refs;
mod type_tag;
mod value;

pub use abi_slot::*;
pub use arena::*;
pub use bake::*;
pub use definition::*;
pub use fixup::*;
pub use object::*;
pub use ptr::*;
pub use root_visitor::*;
pub use shared_value::*;
pub use type_desc::*;
pub use type_refs::*;
pub use type_tag::*;
pub use value::*;

/// The name of a symbol that `bex2_runtime` defines, and that compiled programs
/// and Rust packages refer to. It has a hash of the native ABI in it, so that
/// objects built for another ABI fail to link.
///
/// The test `the_abi_symbol_has_the_hash_of_the_abi` in `bex2_runtime` fails
/// when the ABI changes, and prints the name to put here.
#[macro_export]
macro_rules! native_abi_symbol {
    () => {
        "baml_abi_7468a25575e10dd8"
    };
}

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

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

pub const CARD_SHIFT: usize = 9;

pub const CARD_DIRTY: u8 = 0x00;

#[inline]
#[expect(unsafe_code)]
pub unsafe fn dirty_card_atomic(card_table_bias: *mut u8, addr: usize) {
    let ptr = card_table_bias.wrapping_add(addr >> CARD_SHIFT);
    let atom = unsafe { ::core::sync::atomic::AtomicU8::from_ptr(ptr) };
    if atom.load(::core::sync::atomic::Ordering::Relaxed) != CARD_DIRTY {
        atom.store(CARD_DIRTY, ::core::sync::atomic::Ordering::Relaxed);
    }
}

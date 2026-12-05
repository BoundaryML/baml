// The offsets and sizes here are what compiled code is given, and they are
// asserted as numbers: a pointer is 8 bytes, and the flags of a value header
// are in the top byte of its word.
#[cfg(not(all(target_pointer_width = "64", target_endian = "little")))]
compile_error!("the heap layouts are for 64-bit little-endian targets");

/// Computes the compile-time byte offset of an unsized tail field `$field` in
/// a `#[repr(C, align(16))]` DST `$object`.
macro_rules! tail_offset_of {
    ($object:ty, $field:ident) => {{
        const {
            #[repr(C, align(16))]
            struct ProbeBuf([u8; 512]);
            let buf = ProbeBuf([0; 512]);
            let probe = ::core::ptr::slice_from_raw_parts(&raw const buf, 0) as *const $object;
            #[expect(unsafe_code)]
            // SAFETY: only computing the offset of `$field` inside `buf`.
            unsafe {
                (&raw const (*probe).$field)
                    .cast::<u8>()
                    .offset_from_unsigned(probe.cast::<u8>())
            }
        }
    }};
}

pub mod abi;
mod arena;
pub mod layout;
mod object;
mod ptr;
mod shared_value;
pub mod static_meta;
mod type_tag;
mod value;

pub use abi::*;
pub use arena::*;
pub use layout::*;
pub use object::*;
pub use ptr::*;
pub use shared_value::*;
pub use static_meta::*;
pub use type_tag::*;
pub use value::*;

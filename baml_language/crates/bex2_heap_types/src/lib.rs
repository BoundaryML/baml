// The offsets and sizes here are what compiled code is given, and they are
// asserted as numbers: a pointer is 8 bytes, and the flags of a value header
// are in the top byte of its word.
#[cfg(not(all(target_pointer_width = "64", target_endian = "little")))]
compile_error!("the heap layouts are for 64-bit little-endian targets");

mod arena;
mod object;
mod ptr;
mod shared_value;
mod type_tag;
mod value;

pub use arena::*;
pub use object::*;
pub use ptr::*;
pub use shared_value::*;
pub use type_tag::*;
pub use value::*;

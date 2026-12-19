use crate::Object;

pub const WORD_BYTES: usize = size_of::<u64>();

pub const CLEANED: u64 = 0b001;

pub const FORWARDED: u64 = 0b010;

pub const OBJECT_BODY: u64 = 0b100;

pub const HEADER_FLAGS: u64 = CLEANED | FORWARDED | OBJECT_BODY;

pub const OBJECT_CELL_WORDS: usize = size_of::<Object>() / WORD_BYTES;

const _: () = assert!(
    size_of::<Object>().is_multiple_of(WORD_BYTES) && align_of::<Object>() == WORD_BYTES,
    "an object cell is a whole number of aligned words"
);

pub(crate) const fn cell_tag(variant: u64) -> u64 {
    (variant << 3) | OBJECT_BODY
}

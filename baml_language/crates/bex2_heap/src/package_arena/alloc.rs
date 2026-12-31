use std::mem::{align_of, needs_drop, size_of};

use bex2_heap_types::ImageExtents;

use crate::layout::align_up_16;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ArenaCapacity {
    pub image: ImageExtents,
    pub data: usize,
    pub drops: usize,
}

pub const ARENA_DATA_MAX_ALIGN: usize = 16;

/// Bumps `cursor` past `size` bytes aligned to `align` and returns where they
/// start. A cursor counts bytes from a 16-byte boundary, so what it counts is
/// aligned exactly when its address is. The sizer and the builder both go
/// through here, so their arithmetic cannot differ.
pub(super) fn bump(cursor: &mut usize, size: usize, align: usize) -> usize {
    assert!(
        align.is_power_of_two() && align <= ARENA_DATA_MAX_ALIGN,
        "arena alignment must be a power of two no larger than {ARENA_DATA_MAX_ALIGN}, got {align}"
    );
    let start = cursor
        .checked_next_multiple_of(align)
        .expect("PackageArena size overflow");
    *cursor = start.checked_add(size).expect("PackageArena size overflow");
    start
}

/// Room in a package arena, asked for one piece at a time.
///
/// An arena is sized and then filled by two passes that must ask for the
/// same things in the same order. [`PackageArenaSizer`](super::PackageArenaSizer)
/// implements this by counting, and
/// [`PackageArenaBuilder`](super::PackageArenaBuilder) by handing out memory, so requests
/// written once against this trait serve both passes and cannot drift apart.
pub trait ArenaAlloc {
    type Place: Copy;

    fn alloc_data(&mut self, size: usize, align: usize) -> Self::Place;

    /// Room in the arena's list of drops for one more [`ArenaDrop`](bex2_heap_types::ArenaDrop). The
    /// builder fills it in when what it releases has been written:
    /// something not yet written must not be released.
    fn alloc_drop_node(&mut self);

    fn alloc_value<T>(&mut self) -> Self::Place {
        let place = self.alloc_data(size_of::<T>(), align_of::<T>());
        if const { needs_drop::<T>() } {
            self.alloc_drop_node();
        }
        place
    }

    fn alloc_unsized_object<T: ?Sized>(&mut self, total_size: usize) -> Self::Place {
        let place = self.alloc_data(align_up_16(total_size), 16);
        if const { needs_drop::<T>() } {
            self.alloc_drop_node();
        }
        place
    }

    fn alloc_slice<T>(&mut self, len: usize) -> Option<Self::Place> {
        if len == 0 {
            return None;
        }
        let byte_len = len
            .checked_mul(size_of::<T>())
            .expect("PackageArena slice size overflow");
        let place = self.alloc_data(byte_len, align_of::<T>());
        if const { needs_drop::<T>() } {
            self.alloc_drop_node();
        }
        Some(place)
    }
}

//! The first pass: counting what an arena will need.

use bex2_heap_types::ImageExtents;

use super::alloc::{ArenaAlloc, ArenaCapacity, bump};

/// Counts the data and the drops a sequence of arena allocations needs. Its
/// arithmetic is [`PackageArenaBuilder`](super::PackageArenaBuilder)'s: both
/// are [`ArenaAlloc`].
#[derive(Debug, Default, Clone, Copy)]
pub struct PackageArenaSizer {
    /// Bytes of data reserved so far.
    data: usize,
    /// How many drops have been asked for.
    drops: usize,
}

impl ArenaAlloc for PackageArenaSizer {
    type Place = ();

    fn alloc_data(&mut self, size: usize, align: usize) {
        bump(&mut self.data, size, align);
    }

    fn alloc_drop_node(&mut self) {
        self.drops += 1;
    }
}

impl PackageArenaSizer {
    pub const fn new() -> Self {
        Self { data: 0, drops: 0 }
    }

    /// The capacity of an arena that holds what was counted and no image.
    pub const fn capacity(self) -> ArenaCapacity {
        self.capacity_with_image(ImageExtents {
            read_only: 0,
            text: 0,
            data: 0,
        })
    }

    /// The capacity of an arena that holds what was counted beside an image
    /// of the given extents.
    pub const fn capacity_with_image(self, image: ImageExtents) -> ArenaCapacity {
        ArenaCapacity {
            image,
            data: self.data,
            drops: self.drops,
        }
    }
}

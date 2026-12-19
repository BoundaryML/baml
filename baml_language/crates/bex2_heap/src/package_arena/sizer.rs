use bex2_heap_types::ImageExtents;

use super::alloc::{ArenaAlloc, ArenaCapacity, bump};

#[derive(Debug, Default, Clone, Copy)]
pub struct PackageArenaSizer {
    data: usize,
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

    pub const fn capacity(self) -> ArenaCapacity {
        self.capacity_with_image(ImageExtents {
            read_only: 0,
            text: 0,
            data: 0,
        })
    }

    pub const fn capacity_with_image(self, image: ImageExtents) -> ArenaCapacity {
        ArenaCapacity {
            image,
            data: self.data,
            drops: self.drops,
        }
    }
}

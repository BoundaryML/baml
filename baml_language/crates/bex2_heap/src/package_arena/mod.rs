//! Contiguous [`PackageArena`] sizer and bump-allocator builder on top of
//! `bex2_heap_types`.
//!
//! An arena is one region of memory mapped from the operating system, laid
//! out as the arena's own fields and its list of drops, then the constants,
//! the machine code and the static data of the scion image it carries, if
//! any, then its declarations and whatever else stays writable. The image's
//! sections are placed whole, where
//! [`ImageExtents`](bex2_heap_types::ImageExtents) says; the rest is asked
//! for one piece at a time.
//!
//! Callers first size everything with [`PackageArenaSizer`], map one exact
//! [`PackageArena`] via [`PackageArenaBuilder::new`], write everything in
//! place, and call [`PackageArenaBuilder::finish`]. Both passes ask for room
//! through [`ArenaAlloc`], which the sizer implements by counting and the
//! builder by handing out memory, so a sequence of requests written once
//! against the trait sizes and fills an arena identically.
//!
//! While the builder exists the whole region is writable and none of it is
//! executable. Finishing makes the code executable, and it, the constants and
//! the arena's own fields unwritable.
//!
//! [`PackageArena::list_to_ref`] verifies that every [`ArenaList`] lies inside
//! the arena, in any of its sections.
//!
//! [`PackageArena`]: bex2_heap_types::PackageArena
//! [`PackageArena::list_to_ref`]: bex2_heap_types::PackageArena::list_to_ref
//! [`ArenaList`]: bex2_heap_types::ArenaList

mod alloc;
mod builder;
mod pages;
mod sizer;

pub use alloc::{ARENA_DATA_MAX_ALIGN, ArenaAlloc, ArenaCapacity};

pub use builder::{ImageSections, PackageArenaBuilder};
pub use sizer::PackageArenaSizer;

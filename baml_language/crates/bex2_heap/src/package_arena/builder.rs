//! The second pass: mapping an arena and filling it.

use std::{
    io,
    mem::{align_of, needs_drop, size_of},
    ptr::NonNull,
};

use bex2_heap_types::{
    ArenaDrop, ArenaList, ArenaMap, ArenaSection, ArenaSections, ImageExtents, MapEntry, Object,
    PackageArena, ThinPtr,
};

use super::{
    alloc::{ArenaAlloc, ArenaCapacity, bump},
    pages::{self, Protection},
};
use crate::{layout::align_up_16, space::os_page_size};

/// Frees a [`PackageArena`] allocated by [`PackageArenaBuilder`].
///
/// # Safety
/// Called only by [`PackageArena::release`] after every registered [`ArenaDrop`]
/// has run and no references into the arena remain.
unsafe fn free_package_arena(arena: ThinPtr<PackageArena>) {
    // SAFETY: the caller's contract: the arena is still mapped and nothing
    // else refers to it.
    let contents_len = usize::try_from(*unsafe { arena.as_ref() }.size())
        .unwrap_or_else(|_| unreachable!("arena size fits in usize"));
    // `PackageArenaBuilder::new` mapped exactly the arena's fields and its contents.
    let mapped_len = PackageArena::contents_offset() + contents_len;
    // SAFETY: what `pages::map` returned for that length, and by the
    // caller's contract nothing refers into it.
    unsafe { pages::unmap(arena.addr().cast::<u8>(), mapped_len) };
}

/// Where the sections of the image an arena carries are, while the arena is
/// built: all of it writable, none of it executable yet.
#[derive(Debug, Clone, Copy)]
pub struct ImageSections {
    pub read_only: NonNull<[u8]>,
    pub text: NonNull<[u8]>,
    pub data: NonNull<[u8]>,
}

/// Bump-allocates heap objects, [`ArenaList`]s, [`ArenaMap`]s, and [`ArenaDrop`]
/// nodes into one contiguous [`PackageArena`].
///
/// If dropped before [`Self::finish`] (e.g. on panic), every already-registered
/// object/list is released and the arena is unmapped.
pub struct PackageArenaBuilder {
    arena: ThinPtr<PackageArena>,
    image: ImageSections,
    /// What [`ArenaAlloc::alloc_data`] hands out: the data section after
    /// the image's own data. `data_used` and `data_capacity` count from it.
    data_base: NonNull<u8>,
    data_used: usize,
    data_capacity: usize,
    /// How many drops the arena's list has room for.
    drops_capacity: usize,
    /// How many of those have been asked for. How many have been filled in
    /// is the length of the arena's own list.
    drops_requested: usize,
}

impl PackageArenaBuilder {
    /// Maps a new zeroed [`PackageArena`] with the given capacity. All of it
    /// is writable, and none of it executable, until [`Self::finish`].
    pub fn new(capacity: ArenaCapacity) -> Self {
        let page = os_page_size();
        assert!(
            page as u64 <= ImageExtents::MAX_PAGE,
            "a page of {page} bytes is larger than an image is laid out for"
        );
        let overflow = "PackageArena size overflow";
        let in_memory = |n: Option<u64>| n.and_then(|n| usize::try_from(n).ok()).expect(overflow);
        let end_of = |offset: usize, len: usize| offset.checked_add(len).expect(overflow);
        let image = capacity.image;
        let (read_only_len, text_len, image_data_len) = (
            in_memory(Some(image.read_only)),
            in_memory(Some(image.text)),
            in_memory(Some(image.data)),
        );

        // The list of drops and the image's constants share the pages of
        // the arena's own fields, which have the same access. The code
        // starts on a page boundary, with the constants before it and the
        // data after any page of it.
        let drops_offset =
            PackageArena::contents_offset().next_multiple_of(align_of::<ArenaDrop>());
        let drops_len = capacity
            .drops
            .checked_mul(size_of::<ArenaDrop>())
            .expect(overflow);
        let read_only_before_text = in_memory(image.read_only_before_text());
        let text_offset = end_of(end_of(drops_offset, drops_len), read_only_before_text)
            .checked_next_multiple_of(page)
            .expect(overflow);
        let read_only_offset = text_offset - read_only_before_text;
        let data_offset = end_of(text_offset, in_memory(image.data_after_text()));
        // Declarations follow the image's own data.
        let image_data_end = image_data_len.checked_next_multiple_of(16).expect(overflow);
        let data_len = end_of(image_data_end, capacity.data);
        let mapped_len = end_of(data_offset, data_len)
            .checked_next_multiple_of(page)
            .expect(overflow);
        let contents_len = mapped_len - PackageArena::contents_offset();

        let base = pages::map(mapped_len);
        let wide = PackageArena::ptr_from_raw(base, contents_len);
        let section = |offset: usize, len: usize| ArenaSection {
            offset: offset as u64,
            len: len as u64,
        };
        // SAFETY: `base` is a fresh page-aligned mapping of `mapped_len`
        // bytes, which is the arena's fields and `contents_len` more, and
        // the list of drops starts inside it, aligned.
        unsafe {
            PackageArena::init_header(
                wide,
                contents_len as u64,
                Some(free_package_arena),
                ArenaSections {
                    read_only: section(read_only_offset, read_only_len),
                    text: section(text_offset, text_len),
                    data: section(data_offset, data_len),
                },
                (capacity.drops != 0).then(|| base.add(drops_offset).cast::<ArenaDrop>()),
            );
        }
        // SAFETY: an arena was just initialized there.
        let arena = unsafe { ThinPtr::<PackageArena>::from_addr(base.cast()) };
        // SAFETY: every offset is inside the mapping or at its end.
        let bytes_at = |offset: usize, len: usize| {
            NonNull::slice_from_raw_parts(unsafe { base.add(offset) }, len)
        };
        Self {
            arena,
            image: ImageSections {
                read_only: bytes_at(read_only_offset, read_only_len),
                text: bytes_at(text_offset, text_len),
                data: bytes_at(data_offset, image_data_len),
            },
            // SAFETY: inside the mapping or at its end, as above.
            data_base: unsafe { base.add(data_offset + image_data_end) },
            data_used: 0,
            data_capacity: capacity.data,
            drops_capacity: capacity.drops,
            drops_requested: 0,
        }
    }

    /// Where the image this arena was given room for goes. The caller
    /// fills these in before finishing.
    pub fn image_sections(&mut self) -> ImageSections {
        self.image
    }

    /// Returns the [`ThinPtr<PackageArena>`] being built.
    pub fn arena_ptr(&self) -> ThinPtr<PackageArena> {
        self.arena
    }

    /// Puts `drop` on the arena's list of things to release, in room that
    /// [`ArenaAlloc::alloc_drop_node`] was asked for.
    ///
    /// # Safety
    /// `drop` is for something initialized in this arena that has not been
    /// registered before.
    unsafe fn link_drop(&mut self, drop: ArenaDrop) {
        let registered = unsafe { self.arena.as_ref() }.drops().len();
        assert!(
            registered < self.drops_requested as u64,
            "a drop was registered that no room was asked for"
        );
        // SAFETY: the builder has the arena to itself, and fewer drops are
        // registered than were asked for, which is no more than its list
        // has room for.
        unsafe { PackageArena::push_drop(self.arena, drop) };
    }

    /// Reserves an uninitialized slot for a sized object `T` without registering a drop yet.
    pub fn reserve_slot<T>(&mut self) -> NonNull<T> {
        self.alloc_data(size_of::<T>(), align_of::<T>()).cast()
    }

    /// Reserves an uninitialized 16-byte-aligned slot for an unsized object of
    /// `total_size` bytes without registering a drop yet.
    pub fn reserve_unsized_slot(&mut self, total_size: usize) -> NonNull<u8> {
        self.alloc_data(align_up_16(total_size), 16)
    }

    /// Registers an [`ArenaDrop::object`] node for an already-initialized heap
    /// object living inside this arena.
    ///
    /// # Safety
    /// `obj` must point to a completely initialized `bex2_heap_types` heap object
    /// inside this arena that has not been registered for drop before.
    pub unsafe fn register_object_drop(&mut self, obj: ThinPtr<Object>) {
        self.alloc_drop_node();
        unsafe { self.link_drop(ArenaDrop::object(obj)) };
    }

    /// Registers an [`ArenaDrop::list`] node for an already-initialized slice
    /// living inside this arena.
    ///
    /// # Safety
    /// `first` must point to `len` initialized `T` elements inside this arena
    /// that have not been registered for drop before.
    pub unsafe fn register_list_drop<T>(&mut self, first: NonNull<T>, len: usize) {
        self.alloc_drop_node();
        unsafe { self.link_drop(ArenaDrop::list(first, len)) };
    }

    /// Allocates and writes a sized `bex2_heap_types` heap object `T`,
    /// automatically registering an [`ArenaDrop::object`] node when `needs_drop::<T>()`.
    ///
    /// `T` must be a valid `bex2_heap_types` object layout starting with an
    /// initialized `ObjectHeader` (because [`ArenaDrop::object`] drops via `entomb()`).
    pub fn write_object<T>(&mut self, val: T) -> ThinPtr<T> {
        let slot = self.alloc_value::<T>().cast::<T>();
        unsafe {
            slot.write(val);
            let thin = ThinPtr::<T>::from_addr(slot.cast());
            if const { needs_drop::<T>() } {
                self.link_drop(ArenaDrop::object(thin.cast()));
            }
            thin
        }
    }

    /// Allocates and writes a single sized Rust value `T` inside this arena,
    /// automatically registering an [`ArenaDrop::list`] node of length 1 when
    /// `needs_drop::<T>()`. Unlike [`Self::write_object`], `T` does not need an
    /// `ObjectHeader`.
    pub fn write_value<T>(&mut self, val: T) -> ThinPtr<T> {
        let slot = self.alloc_value::<T>().cast::<T>();
        unsafe {
            slot.write(val);
            if const { needs_drop::<T>() } {
                self.link_drop(ArenaDrop::list(slot, 1));
            }
            ThinPtr::<T>::from_addr(slot.cast())
        }
    }

    /// Writes `items` into a contiguous [`ArenaList<T>`], automatically
    /// registering an [`ArenaDrop::list`] node when `needs_drop::<T>()`.
    pub fn write_slice<T>(&mut self, items: impl ExactSizeIterator<Item = T>) -> ArenaList<T> {
        let len = items.len();
        let Some(first) = self.alloc_slice::<T>(len) else {
            return ArenaList::empty();
        };
        let first = first.cast::<T>();
        let mut written = 0usize;
        for item in items {
            assert!(written < len, "ExactSizeIterator yielded more than len()");
            unsafe { first.as_ptr().add(written).write(item) };
            written += 1;
        }
        assert_eq!(written, len, "ExactSizeIterator yielded fewer than len()");
        if const { needs_drop::<T>() } {
            unsafe { self.link_drop(ArenaDrop::list(first, len)) };
        }
        unsafe { ArenaList::from_raw_parts(first, len as u64) }
    }

    /// Writes `entries` into an [`ArenaMap<K, V>`].
    pub fn write_map<K, V>(
        &mut self,
        entries: impl ExactSizeIterator<Item = (K, V)>,
    ) -> ArenaMap<K, V> {
        ArenaMap::from_list(self.write_slice(entries.map(MapEntry::from)))
    }

    /// Consumes the builder and returns the finished [`ThinPtr<PackageArena>`]:
    /// its machine code is executable, and that, its constants and its own
    /// fields are no longer writable.
    ///
    /// # Panics
    /// If the operating system refuses to change the access of part of the
    /// arena. Use [`Self::try_finish`] to handle that.
    pub fn finish(self) -> ThinPtr<PackageArena> {
        self.try_finish()
            .unwrap_or_else(|error| panic!("could not protect a package arena: {error}"))
    }

    /// [`Self::finish`], reporting a refusal by the operating system instead
    /// of panicking. On failure the arena is released.
    pub fn try_finish(self) -> io::Result<ThinPtr<PackageArena>> {
        debug_assert!(
            self.data_used == self.data_capacity && self.drops_requested == self.drops_capacity,
            "the arena was sized for something other than what was built in it"
        );
        let arena = self.arena;
        let base = arena.addr().cast::<u8>();
        // The arena's fields, its drops and the image's constants: every
        // page before the code.
        let text = self.image.text;
        let read_only_pages = text.addr().get() - base.addr().get();
        // SAFETY: a whole number of pages at the start of the arena's
        // mapping, and `self` holds no reference into them.
        unsafe { pages::protect(base, read_only_pages, Protection::Read)? };
        if !text.is_empty() {
            let text_pages = text.len().next_multiple_of(os_page_size());
            // SAFETY: `new` mapped at least the code rounded up to a page
            // before the data, and `self` holds no reference into it.
            unsafe {
                pages::protect(text.cast(), text_pages, Protection::ReadExecute)?;
                pages::flush_instruction_cache(text.cast(), text.len())?;
            }
        }
        // The arena is the caller's now: do not release it as an abandoned
        // builder would. Nothing else in the builder owns anything.
        std::mem::forget(self);
        Ok(arena)
    }
}

impl ArenaAlloc for PackageArenaBuilder {
    type Place = NonNull<u8>;

    fn alloc_data(&mut self, size: usize, align: usize) -> NonNull<u8> {
        let start = bump(&mut self.data_used, size, align);
        assert!(
            self.data_used <= self.data_capacity,
            "PackageArenaBuilder capacity exceeded: need {} bytes, capacity is {}",
            self.data_used,
            self.data_capacity
        );
        // SAFETY: `start + size <= data_capacity`, so the offset is inside
        // the data section.
        unsafe { self.data_base.add(start) }
    }

    fn alloc_drop_node(&mut self) {
        self.drops_requested += 1;
        assert!(
            self.drops_requested <= self.drops_capacity,
            "PackageArenaBuilder drop capacity exceeded: room for {} was sized",
            self.drops_capacity
        );
    }
}

impl Drop for PackageArenaBuilder {
    fn drop(&mut self) {
        // Only reached for a builder that was never finished.
        unsafe { PackageArena::release(self.arena) };
    }
}

#[cfg(test)]
mod tests {
    use std::{
        ptr::NonNull,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use bex2_heap_types::{
        ImageExtents, MapEntry, PackageArena, SharedStr, StringHash, StringObject,
    };

    use super::PackageArenaBuilder;
    use crate::package_arena::{ArenaAlloc, PackageArenaSizer};

    struct CountedDrop<'a>(&'a AtomicUsize);

    impl Drop for CountedDrop<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn builder_writes_objects_slices_maps_and_releases_cleanly() {
        let drops = AtomicUsize::new(0);
        let mut sizer = PackageArenaSizer::new();
        sizer.alloc_value::<StringObject>();
        sizer.alloc_slice::<CountedDrop<'_>>(3);
        sizer.alloc_slice::<MapEntry<SharedStr, u64>>(2);
        let cap = sizer.capacity();
        // One drop each for the string, the slice and the map: none of them
        // takes room in the data.
        assert_eq!(cap.drops, 3);

        let text = "a heap string longer than twenty-nine bytes for arena test";
        let shared = SharedStr::from(text);

        let mut builder = PackageArenaBuilder::new(cap);
        let str_ptr = builder.write_object(StringObject::new(
            StringHash::zero(),
            shared.byte_len() as u64,
            shared.char_len() as u64,
            Some(shared),
        ));
        let list = builder.write_slice((0..3).map(|_| CountedDrop(&drops)));
        let map = builder.write_map(
            [
                (SharedStr::from("alpha"), 10_u64),
                (SharedStr::from("beta"), 20_u64),
            ]
            .into_iter(),
        );
        let arena = builder.finish();

        unsafe {
            let arena_ref = arena.as_ref().get();
            assert_eq!(str_ptr.as_ref().text.as_deref(), Some(text));
            assert_eq!(arena_ref.list_to_ref(&list).unwrap().len(), 3);
            let entries = map.entries(arena_ref).unwrap();
            assert_eq!(entries.len(), 2);
            assert_eq!((&*entries[0].key, entries[0].value), ("alpha", 10));
            assert_eq!((&*entries[1].key, entries[1].value), ("beta", 20));
        }

        assert_eq!(drops.load(Ordering::SeqCst), 0);
        unsafe { PackageArena::release(arena) };
        assert_eq!(drops.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn abandoning_builder_releases_registered_items() {
        let drops = AtomicUsize::new(0);
        let mut sizer = PackageArenaSizer::new();
        sizer.alloc_slice::<CountedDrop<'_>>(2);
        let cap = sizer.capacity();

        {
            let mut builder = PackageArenaBuilder::new(cap);
            let _ = builder.write_slice((0..2).map(|_| CountedDrop(&drops)));
            assert_eq!(drops.load(Ordering::SeqCst), 0);
        }
        assert_eq!(drops.load(Ordering::SeqCst), 2);
    }

    /// A function with the C signature `fn() -> i32` that returns 42.
    #[cfg(target_arch = "aarch64")]
    const RETURN_42: &[u8] = &[
        0x40, 0x05, 0x80, 0x52, // mov w0, #42
        0xc0, 0x03, 0x5f, 0xd6, // ret
    ];
    #[cfg(target_arch = "x86_64")]
    const RETURN_42: &[u8] = &[
        0xb8, 0x2a, 0x00, 0x00, 0x00, // mov eax, 42
        0xc3, // ret
    ];

    #[cfg(all(
        any(unix, windows),
        any(target_arch = "aarch64", target_arch = "x86_64")
    ))]
    #[test]
    fn arena_carries_an_image_beside_its_data() {
        let image = ImageExtents {
            read_only: 5,
            text: RETURN_42.len() as u64,
            data: 3,
        };
        let mut sizer = PackageArenaSizer::new();
        sizer.alloc_data(8, 8);
        let mut builder = PackageArenaBuilder::new(sizer.capacity_with_image(image));
        let places = builder.image_sections();
        let cell = builder.alloc_data(8, 8).cast::<u64>();
        unsafe {
            cell.write(7);
            places
                .text
                .cast::<u8>()
                .copy_from_nonoverlapping(NonNull::from(&RETURN_42[0]), RETURN_42.len());
            places
                .read_only
                .cast::<u8>()
                .copy_from_nonoverlapping(NonNull::from(&b"hello"[0]), 5);
            places.data.cast::<u8>().write(9);
        }
        let arena = builder.try_finish().unwrap();

        let sections = *unsafe { arena.as_ref() }.sections();
        let page = crate::space::os_page_size() as u64;
        let address = |section: NonNull<[u8]>| section.addr().get();
        // The header's extents are where the builder said the image goes.
        assert_eq!(sections.text.range_in(arena).start, address(places.text));
        assert_eq!(sections.text.len, image.text);
        assert_eq!(
            sections.read_only.range_in(arena).start,
            address(places.read_only)
        );
        assert_eq!(sections.read_only.len, 5);
        assert_eq!(sections.data.range_in(arena).start, address(places.data));
        // The image's sections lie where its extents alone say, relative to
        // the code: that is what lets a compiler resolve references between
        // them before the arena exists.
        assert_eq!(sections.text.offset % page, 0);
        assert_eq!(
            sections.text.offset - sections.read_only.offset,
            image.read_only_before_text().unwrap()
        );
        assert_eq!(
            sections.data.offset - sections.text.offset,
            image.data_after_text().unwrap()
        );
        // Declarations follow the image's data, aligned for any of them.
        assert_eq!(cell.as_ptr().addr(), address(places.data) + 16);
        assert_eq!(sections.data.len, 16 + 8);

        unsafe {
            // The code runs, the constant reads back, and the data is still writable.
            let function: extern "C" fn() -> i32 = std::mem::transmute(places.text.cast::<u8>());
            assert_eq!(function(), 42);
            assert_eq!(
                std::slice::from_raw_parts(places.read_only.cast::<u8>().as_ptr(), 5),
                b"hello"
            );
            cell.write(cell.read() + 1);
            assert_eq!(cell.read(), 8);
            PackageArena::release(arena);
        }

        // An arena with no image has those sections empty, and its fields
        // and its data on a page each.
        let mut sizer = PackageArenaSizer::new();
        sizer.alloc_data(16, 16);
        let mut builder = PackageArenaBuilder::new(sizer.capacity());
        builder.alloc_data(16, 16);
        let plain = builder.finish();
        let sections = unsafe { arena_sections(plain) };
        assert_eq!(sections.text.len, 0);
        assert_eq!(sections.read_only.len, 0);
        assert_eq!((sections.data.offset, sections.data.len), (page, 16));
        let contents_end =
            PackageArena::contents_offset() as u64 + *unsafe { plain.as_ref() }.size();
        assert_eq!(contents_end, 2 * page);
        unsafe { PackageArena::release(plain) };
    }

    unsafe fn arena_sections(
        arena: bex2_heap_types::ThinPtr<PackageArena>,
    ) -> bex2_heap_types::ArenaSections {
        *unsafe { arena.as_ref() }.sections()
    }
}

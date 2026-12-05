//! Contiguous [`PackageArena`] sizer and bump-allocator builder.
//!
//! Because [`PackageArena::list_to_ref`] verifies that every [`ArenaList`] lies
//! inside the single contiguous `PackageArena::data` byte slice, callers first
//! size all objects, lists, maps, and [`ArenaDrop`] nodes with
//! [`PackageArenaSizer`], allocate one exact [`PackageArena`] via
//! [`PackageArenaBuilder::with_capacity`], write everything in place, and call
//! [`PackageArenaBuilder::finish`].

use std::{
    alloc::{self, Layout},
    mem::{align_of, needs_drop, size_of},
    ptr::NonNull,
};

use baml_heap2_types::{
    ArenaDrop, ArenaList, ArenaMap, Object, PackageArena, ThinPtr, align_up_16,
};

/// Computes the exact `PackageArena::data` byte capacity needed for a sequence
/// of arena allocations, matching [`PackageArenaBuilder`]'s alignment math
/// byte-for-byte.
#[derive(Debug, Default, Clone, Copy)]
pub struct PackageArenaSizer {
    cursor: usize,
}

impl PackageArenaSizer {
    pub const fn new() -> Self {
        Self { cursor: 0 }
    }

    /// Advances `cursor` so that `PackageArena::data_offset() + cursor` is a
    /// multiple of `align` (`align <= 16`, power of two).
    fn align_to(&mut self, align: usize) {
        assert!(
            align > 0 && align <= 16 && align.is_power_of_two(),
            "arena alignment must be a power of two <= 16, got {align}"
        );
        let abs = PackageArena::data_offset() + self.cursor;
        let aligned_abs = (abs + align - 1) & !(align - 1);
        self.cursor = aligned_abs - PackageArena::data_offset();
    }

    /// Reserves `size` bytes aligned to `align`.
    pub fn reserve_raw(&mut self, size: usize, align: usize) {
        self.align_to(align);
        self.cursor = self
            .cursor
            .checked_add(size)
            .expect("PackageArenaSizer overflow");
    }

    /// Reserves space for one [`ArenaDrop`] node.
    pub fn reserve_drop(&mut self) {
        self.reserve_raw(size_of::<ArenaDrop>(), align_of::<ArenaDrop>());
    }

    /// Reserves space for a sized heap object `T` (and its [`ArenaDrop`] node if
    /// `needs_drop::<T>()`).
    pub fn reserve_object<T>(&mut self) {
        self.reserve_raw(size_of::<T>(), align_of::<T>());
        if const { needs_drop::<T>() } {
            self.reserve_drop();
        }
    }

    /// Reserves space for a 16-byte-aligned unsized heap object `T` of
    /// `total_size` bytes (and its [`ArenaDrop`] node if `needs_drop::<T>()`).
    pub fn reserve_unsized_object<T: ?Sized>(&mut self, total_size: usize) {
        self.reserve_raw(align_up_16(total_size), 16);
        if const { needs_drop::<T>() } {
            self.reserve_drop();
        }
    }

    /// Reserves space for an [`ArenaList<T>`] of `len` elements (and its
    /// [`ArenaDrop`] node if `len > 0 && needs_drop::<T>()`).
    pub fn reserve_slice<T>(&mut self, len: usize) {
        if len == 0 {
            return;
        }
        let byte_len = len
            .checked_mul(size_of::<T>())
            .expect("PackageArenaSizer slice size overflow");
        self.reserve_raw(byte_len, align_of::<T>());
        if const { needs_drop::<T>() } {
            self.reserve_drop();
        }
    }

    /// Reserves space for an [`ArenaMap<K, V>`] of `len` entries.
    pub fn reserve_map<K, V>(&mut self, len: usize) {
        self.reserve_slice::<(K, V)>(len);
    }

    /// Returns the total `data` byte capacity required.
    pub const fn finish(self) -> usize {
        self.cursor
    }
}

/// Frees a [`PackageArena`] allocated by [`PackageArenaBuilder`].
///
/// # Safety
///
/// Called only by [`PackageArena::release`] after every registered [`ArenaDrop`]
/// has run and no references into the arena remain.
#[expect(unsafe_code)]
unsafe fn free_package_arena(arena: ThinPtr<PackageArena>) {
    // SAFETY: `PackageArena::release` keeps the arena header intact until cleanup runs.
    let data_len = usize::try_from(unsafe { PackageArena::size_from_ptr(arena) })
        .unwrap_or_else(|_| unreachable!("arena size fits in usize"));
    let total = align_up_16(PackageArena::data_offset() + data_len);
    let layout = Layout::from_size_align(total, 16).expect("valid arena layout");
    // SAFETY: allocated in `PackageArenaBuilder::with_capacity` with this exact layout.
    unsafe { alloc::dealloc(arena.addr().cast::<u8>().as_ptr(), layout) };
}

/// Bump-allocates objects, [`ArenaList`]s, [`ArenaMap`]s, and [`ArenaDrop`]
/// nodes into one contiguous [`PackageArena`].
///
/// If dropped before [`Self::finish`] (e.g. on panic), every already-registered
/// object/list is released and the arena allocation is freed cleanly.
pub struct PackageArenaBuilder {
    arena: Option<ThinPtr<PackageArena>>,
    data_base: NonNull<u8>,
    cursor: usize,
    capacity: usize,
}

impl PackageArenaBuilder {
    /// Allocates a new zeroed [`PackageArena`] with `data_bytes` of data capacity.
    #[expect(unsafe_code)]
    pub fn with_capacity(data_bytes: usize) -> Self {
        let total = align_up_16(
            PackageArena::data_offset()
                .checked_add(data_bytes)
                .expect("PackageArena size overflow"),
        );
        let layout = Layout::from_size_align(total, 16).expect("valid PackageArena layout");
        // SAFETY: `total >= PackageArena::data_offset() > 0`.
        let Some(base) = NonNull::new(unsafe { alloc::alloc_zeroed(layout) }) else {
            alloc::handle_alloc_error(layout);
        };
        let wide = PackageArena::ptr_from_raw(base, data_bytes);
        // SAFETY: `base` was just allocated with `layout` and exclusive ownership.
        unsafe {
            PackageArena::init_header(wide, data_bytes as u64, Some(free_package_arena));
        }
        // SAFETY: `base` points to the initialized `PackageArena`.
        let arena = unsafe { ThinPtr::<PackageArena>::from_addr(base.cast()) };
        // SAFETY: `arena` was just initialized above.
        let data_base =
            NonNull::new(unsafe { PackageArena::data_ptr(arena) }).expect("non-null arena data");
        Self {
            arena: Some(arena),
            data_base,
            cursor: 0,
            capacity: data_bytes,
        }
    }

    /// Returns the [`ThinPtr<PackageArena>`] being built.
    pub fn arena_ptr(&self) -> ThinPtr<PackageArena> {
        self.arena
            .expect("PackageArenaBuilder already finished or dropped")
    }

    /// Bump-allocates `size` bytes aligned to `align` inside `PackageArena::data`.
    #[expect(unsafe_code)]
    pub fn alloc_raw(&mut self, size: usize, align: usize) -> NonNull<u8> {
        assert!(
            align > 0 && align <= 16 && align.is_power_of_two(),
            "arena alignment must be a power of two <= 16, got {align}"
        );
        let abs = PackageArena::data_offset() + self.cursor;
        let aligned_abs = (abs + align - 1) & !(align - 1);
        let start = aligned_abs - PackageArena::data_offset();
        let end = start
            .checked_add(size)
            .expect("PackageArenaBuilder cursor overflow");
        assert!(
            end <= self.capacity,
            "PackageArenaBuilder capacity exceeded: need {end} bytes, capacity is {}",
            self.capacity
        );
        self.cursor = end;
        // SAFETY: `start <= self.capacity`, staying inside the arena's `data` allocation.
        let ptr = unsafe { NonNull::new_unchecked(self.data_base.as_ptr().add(start)) };
        debug_assert_eq!(ptr.as_ptr() as usize % align, 0);
        ptr
    }

    /// Reserves an uninitialized slot for a sized object `T` without registering a drop yet.
    pub fn reserve_slot<T>(&mut self) -> NonNull<T> {
        self.alloc_raw(size_of::<T>(), align_of::<T>()).cast()
    }

    /// Reserves an uninitialized 16-byte-aligned slot for an unsized object of
    /// `total_size` bytes without registering a drop yet.
    pub fn reserve_unsized_slot(&mut self, total_size: usize) -> NonNull<u8> {
        self.alloc_raw(align_up_16(total_size), 16)
    }

    /// Registers an [`ArenaDrop::object`] node for an already-initialized object
    /// living inside this arena.
    ///
    /// # Safety
    ///
    /// `obj` must point to a completely initialized object inside this arena that
    /// has not been registered for drop before.
    #[expect(unsafe_code)]
    pub unsafe fn register_object_drop(&mut self, obj: ThinPtr<Object>) {
        let node_ptr = self
            .alloc_raw(size_of::<ArenaDrop>(), align_of::<ArenaDrop>())
            .cast::<ArenaDrop>();
        // SAFETY: caller guarantees `obj` is valid and initialized inside this arena.
        unsafe {
            node_ptr.write(ArenaDrop::object(obj));
            let node_thin = ThinPtr::<ArenaDrop>::from_addr(node_ptr.cast());
            PackageArena::register_drop(self.arena_ptr(), node_thin);
        }
    }

    /// Registers an [`ArenaDrop::list`] node for an already-initialized slice
    /// living inside this arena.
    ///
    /// # Safety
    ///
    /// `first` must point to `len` initialized `T` elements inside this arena
    /// that have not been registered for drop before.
    #[expect(unsafe_code)]
    pub unsafe fn register_list_drop<T>(&mut self, first: NonNull<T>, len: usize) {
        let node_ptr = self
            .alloc_raw(size_of::<ArenaDrop>(), align_of::<ArenaDrop>())
            .cast::<ArenaDrop>();
        // SAFETY: caller guarantees `first..first+len` are valid initialized `T`s.
        unsafe {
            node_ptr.write(ArenaDrop::list(first, len));
            let node_thin = ThinPtr::<ArenaDrop>::from_addr(node_ptr.cast());
            PackageArena::register_drop(self.arena_ptr(), node_thin);
        }
    }

    /// Allocates and writes a sized object `T`, automatically registering an
    /// [`ArenaDrop::object`] node when `needs_drop::<T>()`.
    #[expect(unsafe_code)]
    pub fn write_object<T>(&mut self, val: T) -> ThinPtr<T> {
        let slot = self.reserve_slot::<T>();
        // SAFETY: `slot` is freshly allocated and aligned for `T`.
        unsafe {
            slot.write(val);
            let thin = ThinPtr::<T>::from_addr(slot.cast());
            if const { needs_drop::<T>() } {
                self.register_object_drop(thin.cast());
            }
            thin
        }
    }

    /// Writes `items` into a contiguous [`ArenaList<T>`], automatically
    /// registering an [`ArenaDrop::list`] node when `needs_drop::<T>()`.
    #[expect(unsafe_code)]
    pub fn write_slice<T>(&mut self, items: impl ExactSizeIterator<Item = T>) -> ArenaList<T> {
        let len = items.len();
        if len == 0 {
            return ArenaList::empty();
        }
        let byte_len = len
            .checked_mul(size_of::<T>())
            .expect("ArenaList byte size overflow");
        let first = self.alloc_raw(byte_len, align_of::<T>()).cast::<T>();
        let mut written = 0usize;
        for item in items {
            assert!(written < len, "ExactSizeIterator yielded more than len()");
            // SAFETY: `written < len` stays within the freshly allocated slice.
            unsafe { first.as_ptr().add(written).write(item) };
            written += 1;
        }
        assert_eq!(written, len, "ExactSizeIterator yielded fewer than len()");
        if const { needs_drop::<T>() } {
            // SAFETY: all `len` elements were just written above.
            unsafe { self.register_list_drop(first, len) };
        }
        // SAFETY: `first` points to `len` initialized `T` elements inside this arena.
        unsafe { ArenaList::from_raw_parts(first, len as u64) }
    }

    /// Writes `entries` into an [`ArenaMap<K, V>`].
    pub fn write_map<K, V>(
        &mut self,
        entries: impl ExactSizeIterator<Item = (K, V)>,
    ) -> ArenaMap<K, V> {
        ArenaMap::from_list(self.write_slice(entries))
    }

    /// Returns the number of data bytes allocated so far.
    pub const fn used_bytes(&self) -> usize {
        self.cursor
    }

    /// Returns the total data byte capacity.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Consumes the builder and returns the finished [`ThinPtr<PackageArena>`].
    pub fn finish(mut self) -> ThinPtr<PackageArena> {
        self.arena
            .take()
            .expect("PackageArenaBuilder already finished")
    }
}

impl Drop for PackageArenaBuilder {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        if let Some(arena) = self.arena.take() {
            // SAFETY: builder owns the unfinished arena exclusively.
            unsafe { PackageArena::release(arena) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use baml_heap2_types::{PackageArena, SharedStr, StringObject};

    use super::{PackageArenaBuilder, PackageArenaSizer};

    struct CountedDrop<'a>(&'a AtomicUsize);

    impl Drop for CountedDrop<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    #[expect(unsafe_code)]
    fn builder_writes_objects_slices_maps_and_releases_cleanly() {
        let drops = AtomicUsize::new(0);
        let mut sizer = PackageArenaSizer::new();
        sizer.reserve_object::<StringObject>();
        sizer.reserve_slice::<CountedDrop<'_>>(3);
        sizer.reserve_map::<SharedStr, u64>(2);
        let cap = sizer.finish();

        let mut builder = PackageArenaBuilder::with_capacity(cap);
        let str_ptr = builder.write_object(StringObject::new(SharedStr::from(
            "a heap string longer than twenty-nine bytes for arena test",
        )));
        let list = builder.write_slice((0..3).map(|_| CountedDrop(&drops)));
        let map = builder.write_map(
            [
                (SharedStr::from("alpha"), 10_u64),
                (SharedStr::from("beta"), 20_u64),
            ]
            .into_iter(),
        );
        assert_eq!(builder.used_bytes(), cap);
        let arena = builder.finish();

        // SAFETY: arena is live and immutable until `release` below.
        unsafe {
            let arena_ref = arena.as_ref().get();
            assert_eq!(
                str_ptr.as_ref().as_str(),
                "a heap string longer than twenty-nine bytes for arena test"
            );
            assert_eq!(arena_ref.list_to_ref(&list).unwrap().len(), 3);
            let entries = map.entries(arena_ref).unwrap();
            assert_eq!(entries.len(), 2);
            assert_eq!((&*entries[0].0, entries[0].1), ("alpha", 10));
            assert_eq!((&*entries[1].0, entries[1].1), ("beta", 20));
        }

        assert_eq!(drops.load(Ordering::SeqCst), 0);
        // SAFETY: no references into `arena` remain.
        unsafe { PackageArena::release(arena) };
        assert_eq!(drops.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn abandoning_builder_releases_registered_items() {
        let drops = AtomicUsize::new(0);
        let mut sizer = PackageArenaSizer::new();
        sizer.reserve_slice::<CountedDrop<'_>>(2);
        let cap = sizer.finish();

        {
            let mut builder = PackageArenaBuilder::with_capacity(cap);
            let _ = builder.write_slice((0..2).map(|_| CountedDrop(&drops)));
            assert_eq!(drops.load(Ordering::SeqCst), 0);
        }
        assert_eq!(drops.load(Ordering::SeqCst), 2);
    }
}

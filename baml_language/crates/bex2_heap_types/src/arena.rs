use std::{
    cell::UnsafeCell,
    ops::Range,
    ptr::{self, NonNull},
};

use crate::{Object, ObjectTail, Ref, ThinAccess, ThinPtr};

/// For static packages, they all share a single `PackageArena`.
/// For dynamic packages, each has its own `PackageArena` which is cleaned up when its package is.
///
/// An arena is one region of memory, and `contents` is all of it after these
/// fields. `sections` says what is where in it: constants, machine code, and
/// data. Once the arena is built only the data can be written; these fields
/// and the constants cannot, and the machine code can be run.
#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct PackageArena {
    /// Size of `contents` in bytes
    pub size: u64,
    /// Frees the arena: whatever allocated it provides this.
    /// `None` for an arena that nothing frees.
    ///
    /// Called only by [`PackageArena::release`], once what the arena holds
    /// has been released.
    cleanup: Option<unsafe fn(ThinPtr<PackageArena>)>,
    /// What in the arena owns something that is not in it, and so has to be
    /// released before the arena is freed: a list in the arena, before its
    /// constants, that is no more writable than they are once the arena is
    /// built. The one registered last is released first.
    pub drops: ArenaList<ArenaDrop>,
    /// What is where in `contents`.
    pub sections: ArenaSections,
    // Cells, because what an arena's data holds is written while the arena
    // is borrowed: a field of a declaration that can change is changed, a
    // value that the collector moved is pointed at its new place.
    pub contents: [UnsafeCell<u8>],
}

// SAFETY: `size` is the length of `contents`, and nothing follows it.
#[expect(unsafe_code)]
unsafe impl ObjectTail for PackageArena {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.size
    }
}

/// A run of bytes inside an arena's `contents` that has its own access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ArenaSection {
    /// Byte offset from the start of the arena.
    pub offset: u64,
    /// Length in bytes. Zero when the arena has no such section.
    pub len: u64,
}

impl ArenaSection {
    /// The addresses this section covers in `arena`.
    pub fn range_in(self, arena: ThinPtr<PackageArena>) -> Range<usize> {
        let to_usize =
            |n: u64| usize::try_from(n).unwrap_or_else(|_| unreachable!("an arena is in memory"));
        let start = arena.addr().as_ptr().addr() + to_usize(self.offset);
        start..start + to_usize(self.len)
    }
}

/// The sizes of the three sections of an image: machine code compiled for
/// an arena, with its constants and its static data.
///
/// The compiler lays an image out before the arena that will hold it exists,
/// so where the sections lie relative to each other is fixed by their sizes
/// alone, here, for the compiler and the arena builder both. Everything is
/// placed relative to the start of the code, which is on a page boundary.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ImageExtents {
    pub read_only: u64,
    pub text: u64,
    pub data: u64,
}

impl ImageExtents {
    /// The largest alignment anything in an image can have: the smallest
    /// page size of any target, so that the start of the code is a multiple
    /// of it wherever the arena is mapped.
    pub const MAX_ALIGN: u64 = 4096;

    /// The largest page size of any target. The data starts a multiple of
    /// this after the start of the code, which keeps it off the code's pages
    /// whatever the page size turns out to be.
    pub const MAX_PAGE: u64 = 65536;

    /// How far before the start of the code the constants start: their
    /// length, rounded up so that they are aligned wherever the code is.
    pub const fn read_only_before_text(self) -> Option<u64> {
        self.read_only.checked_next_multiple_of(Self::MAX_ALIGN)
    }

    /// How far after the start of the code the data starts.
    pub const fn data_after_text(self) -> Option<u64> {
        self.text.checked_next_multiple_of(Self::MAX_PAGE)
    }
}

/// What is where in an arena's `contents`, in the order it is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ArenaSections {
    /// An image's constants. They come after the arena's own fields and the
    /// list of what it releases and before the code, and like those fields
    /// are not writable once the arena is built.
    pub read_only: ArenaSection,
    /// Machine code. Executable and not writable once the arena is built.
    pub text: ArenaSection,
    /// An image's static data, then declarations and other mutable data.
    /// Stays writable.
    pub data: ArenaSection,
}

/// Aligned as an arena is, so that a pointer to a slice of these can be cast
/// to a pointer to an arena. The cast keeps the length of the slice and not
/// the type of its elements.
#[repr(align(16))]
struct ArenaStart;

impl PackageArena {
    /// Byte offset of `contents` from the start of a [`PackageArena`].
    #[expect(unsafe_code)]
    pub const fn contents_offset() -> usize {
        #[repr(C, align(16))]
        struct Scratch([u8; 128]);
        let scratch = Scratch([0; 128]);
        let base = &raw const scratch;
        let wide = ptr::slice_from_raw_parts(base.cast::<ArenaStart>(), 0) as *const Self;
        // SAFETY: only the address of `contents` is taken, and the prefix fits inside `Scratch`.
        unsafe {
            (&raw const (*wide).contents)
                .cast::<u8>()
                .offset_from_unsigned(base.cast::<u8>())
        }
    }

    /// Constructs a wide `*mut PackageArena` from an aligned base pointer and
    /// `contents` byte length.
    pub const fn ptr_from_raw(base: NonNull<u8>, contents_len: usize) -> *mut Self {
        ptr::slice_from_raw_parts_mut(base.cast::<ArenaStart>().as_ptr(), contents_len) as *mut Self
    }

    /// Initializes the header fields (`size`, `cleanup`, `sections`, and an
    /// empty list of drops that starts at `drops`) of a freshly allocated
    /// [`PackageArena`]. `drops` is `None` for an arena with room for none.
    ///
    /// # Safety
    ///
    /// - `ptr` must point to a 16-byte-aligned allocation of at least
    ///   `Self::contents_offset() + size` bytes.
    /// - No other reference to the arena exists.
    /// - `drops`, if given, is inside that allocation and aligned for an
    ///   [`ArenaDrop`].
    #[expect(unsafe_code)]
    pub const unsafe fn init_header(
        ptr: *mut Self,
        size: u64,
        cleanup: Option<unsafe fn(ThinPtr<Self>)>,
        sections: ArenaSections,
        drops: Option<NonNull<ArenaDrop>>,
    ) {
        // SAFETY: caller's contract.
        unsafe {
            (&raw mut (*ptr).size).write(size);
            (&raw mut (*ptr).cleanup).write(cleanup);
            // No elements yet, at a place that has room for more: see
            // `push_drop`.
            (&raw mut (*ptr).drops).write(ArenaList {
                len: 0,
                ptr: match drops {
                    Some(first) => Some(ThinPtr::from_addr(first.cast())),
                    None => None,
                },
            });
            (&raw mut (*ptr).sections).write(sections);
        }
    }

    /// Returns the list as a reference with the arena's lifetime if the list is in the arena.
    /// If the list is not from this arena (and is not empty), returns `None`.
    #[expect(unsafe_code)]
    pub fn list_to_ref<'a, T>(&'a self, list: &'a ArenaList<T>) -> Option<&'a [T]> {
        let list = list.as_ptr();
        if list.is_empty() {
            return Some(&[]);
        }
        // Addresses and not pointers: until the list is known to be in the
        // arena, there is no allocation that its end is known to be within.
        let arena = self.contents.as_ptr_range();
        let list_start = list.cast::<u8>().addr();
        let list_size = ::core::mem::size_of::<T>().checked_mul(list.len())?;
        let list_end = list_start.checked_add(list_size)?;

        if arena.start.addr() <= list_start
            && list_end <= arena.end.addr()
            && list.cast::<T>().is_aligned()
        {
            // Made from the arena's own pointer, so that the reference is to
            // memory this arena is borrowed for, whatever the list was made
            // from.
            let first = arena.start.with_addr(list_start).cast::<T>();
            // SAFETY: all of the list is in the arena and aligned, and an
            // arena holds the elements of its lists for as long as it and
            // the list are borrowed.
            Some(unsafe { &*ptr::slice_from_raw_parts(first, list.len()) })
        } else {
            None
        }
    }

    /// Registers `drop` as something to release before the arena is freed.
    ///
    /// # Safety
    ///
    /// - The arena is still being built: nothing else is using it, and its
    ///   fields and its list of drops can be written.
    /// - The list has room for one more than have been registered.
    /// - `drop` was made by [`ArenaDrop::list`] or [`ArenaDrop::object`] for
    ///   something that is in the arena and has not been registered before.
    #[expect(unsafe_code)]
    pub unsafe fn push_drop(arena: ThinPtr<Self>, drop: ArenaDrop) {
        let arena = Self::without_contents(arena);
        // SAFETY: by the caller's contract the arena is this call's alone,
        // and the place after the last registered is in its list.
        unsafe {
            let drops = &raw mut (*arena).drops;
            let first = (&raw const (*drops).ptr)
                .read()
                .unwrap_or_else(|| unreachable!("the list has room for one more"));
            let len = (&raw const (*drops).len).read();
            let index = usize::try_from(len)
                .unwrap_or_else(|_| unreachable!("the list of an arena is in memory"));
            first.addr().cast::<ArenaDrop>().add(index).write(drop);
            (&raw mut (*drops).len).write(len + 1);
        }
    }

    /// Releases what the arena holds, the one registered last first, and
    /// then frees the arena.
    ///
    /// # Safety
    ///
    /// Nothing refers into the arena any more, and this has not been called
    /// for it before.
    #[expect(unsafe_code)]
    pub unsafe fn release(arena: ThinPtr<Self>) {
        // SAFETY: by the caller's contract the arena is this call's alone.
        let fields = unsafe { arena.as_ref() };
        // Only read: a built arena's fields are not writable.
        let (drops, cleanup) = (fields.drops().as_ptr(), *fields.cleanup());
        // Dropped once everything has been released, and also if one release
        // panics: the rest are then released as the panic unwinds, and the
        // arena is freed either way.
        let mut pending = Pending {
            first: drops.cast::<ArenaDrop>(),
            remaining: drops.len(),
            arena,
            cleanup,
        };
        while let Some(drop) = pending.take() {
            // SAFETY: registered for something in the arena that nothing has
            // released, and taken off the list before it is run.
            unsafe { (drop.release)(drop.target, drop.len) }
        }
    }

    /// A pointer to the arena with none of its contents: its other fields are
    /// reached through it.
    const fn without_contents(arena: ThinPtr<Self>) -> *mut Self {
        ptr::slice_from_raw_parts_mut(arena.addr().cast::<ArenaStart>().as_ptr(), 0) as *mut Self
    }
}

impl<'h> Ref<'h, PackageArena> {
    /// The arena with its contents: a thin reference has no length for it.
    #[expect(unsafe_code)]
    pub fn get(self) -> &'h PackageArena {
        let start = self.addr().cast::<ArenaStart>().as_ptr().cast_const();
        // SAFETY: this refers to an arena that is allocated for all of
        // `'h`, and its size is the length of its contents.
        unsafe {
            let size = (&raw const (*(ptr::slice_from_raw_parts(start, 0) as *const PackageArena))
                .size)
                .read();
            let size = usize::try_from(size)
                .unwrap_or_else(|_| unreachable!("the contents of an arena are in memory"));
            &*(ptr::slice_from_raw_parts(start, size) as *const PackageArena)
        }
    }
}

/// What is left to release of an arena, and the arena to free after it.
struct Pending {
    /// The first of the arena's list of drops.
    first: *const ArenaDrop,
    /// How many of the list are left: the last of them is the next to
    /// release.
    remaining: usize,
    arena: ThinPtr<PackageArena>,
    cleanup: Option<unsafe fn(ThinPtr<PackageArena>)>,
}

impl Pending {
    /// Takes the next thing to release off the list.
    #[expect(unsafe_code)]
    fn take(&mut self) -> Option<ArenaDrop> {
        self.remaining = self.remaining.checked_sub(1)?;
        // SAFETY: a registered drop is in the arena, which is not freed
        // before this is dropped.
        Some(unsafe { self.first.add(self.remaining).read() })
    }
}

impl Drop for Pending {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        while let Some(drop) = self.take() {
            // SAFETY: as in `PackageArena::release`.
            unsafe { (drop.release)(drop.target, drop.len) }
        }
        if let Some(cleanup) = self.cleanup {
            // SAFETY: everything the arena holds has been released, and by
            // the contract of `release` nothing refers into it.
            unsafe { cleanup(self.arena) }
        }
    }
}

/// Something in a [`PackageArena`] that owns what is not in the arena: a
/// name, the boxes of a type. An arena is bytes, so it is told what to
/// release by one of these for each such thing, see
/// [`PackageArena::push_drop`].
#[derive(Clone, Copy)]
#[repr(C)]
pub struct ArenaDrop {
    /// Releases what `target` owns.
    release: unsafe fn(NonNull<()>, usize),
    target: NonNull<()>,
    /// How many elements `target` is, if it is a list.
    len: usize,
}

impl ArenaDrop {
    /// For the `len` elements of a list that start at `first`.
    ///
    /// # Safety
    ///
    /// When the arena is released, `first` is `len` elements in it that
    /// nothing else has released.
    #[expect(unsafe_code)]
    pub const unsafe fn list<T>(first: NonNull<T>, len: usize) -> Self {
        /// # Safety
        ///
        /// `first` is `len` elements that nothing else has released.
        unsafe fn release<T>(first: NonNull<()>, len: usize) {
            // SAFETY: the caller's contract.
            unsafe {
                ptr::drop_in_place(ptr::slice_from_raw_parts_mut(
                    first.cast::<T>().as_ptr(),
                    len,
                ));
            }
        }

        Self {
            release: release::<T>,
            target: first.cast(),
            len,
        }
    }

    /// For an object, which is released as
    /// [`entomb`](crate::Mut::entomb) releases it.
    ///
    /// # Safety
    ///
    /// When the arena is released, `object` is an object in it that nothing
    /// else has released, and what `entomb` asks of it is true.
    #[expect(unsafe_code)]
    pub const unsafe fn object(object: ThinPtr<Object>) -> Self {
        /// # Safety
        ///
        /// `object` is an object that nothing else has released or refers
        /// to.
        unsafe fn release(object: NonNull<()>, _len: usize) {
            // SAFETY: the caller's contract.
            unsafe { ThinPtr::<Object>::from_addr(object).as_mut().entomb() }
        }

        Self {
            release,
            target: object.addr(),
            len: 0,
        }
    }
}

/// A list that a [`PackageArena`] holds the elements of.
///
/// It is read where it is, in something the arena holds. It is not `Copy`
/// or `Clone`, so it is not kept for longer than what it was read from.
#[repr(C)]
pub struct ArenaList<T> {
    // Counts only while there is a pointer: every state of the two fields is
    // then a list, and the one of all zeroes is the empty list.
    len: u64,
    ptr: Option<ThinPtr<[T]>>,
}

impl<T> ArenaList<T> {
    /// Where the length is in a list, for what bakes one.
    pub(crate) const LEN_OFFSET: usize = ::core::mem::offset_of!(Self, len);
    /// Where the pointer is in a list, for what bakes one.
    pub(crate) const POINTER_OFFSET: usize = ::core::mem::offset_of!(Self, ptr);

    /// An empty list (no pointer, length 0).
    pub const fn empty() -> Self {
        Self { len: 0, ptr: None }
    }

    /// Creates a list referencing `len` contiguous `T` elements starting at `first`.
    ///
    /// # Safety
    ///
    /// `first` must point to `len` initialized elements stored inside the owning
    /// [`PackageArena`], properly aligned for `T`.
    #[expect(unsafe_code)]
    pub const unsafe fn from_raw_parts(first: NonNull<T>, len: u64) -> Self {
        if len == 0 {
            Self::empty()
        } else {
            Self {
                len,
                // SAFETY: caller's contract.
                ptr: Some(unsafe { ThinPtr::from_addr(first.cast()) }),
            }
        }
    }

    /// The `len` elements that start at `first`, for a test: what builds an
    /// arena is not written yet.
    #[cfg(test)]
    #[expect(unsafe_code)]
    pub(crate) const fn for_test(first: NonNull<T>, len: u64) -> Self {
        Self {
            len,
            // SAFETY: only the address is kept.
            ptr: Some(unsafe { ThinPtr::from_addr(first.cast()) }),
        }
    }

    pub const fn len(&self) -> u64 {
        match self.ptr {
            Some(_) => self.len,
            None => 0,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A list with no elements may give a null pointer.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a word is 64 bits on every target this crate is built for"
    )]
    pub const fn as_ptr(&self) -> *const [T] {
        match self.ptr {
            Some(ptr) => ptr::slice_from_raw_parts(ptr.addr().cast().as_ptr(), self.len as usize),
            None => ptr::slice_from_raw_parts(ptr::null(), 0),
        }
    }

    /// Views the list elements as a slice without checking arena membership.
    ///
    /// # Safety
    ///
    /// The backing [`PackageArena`] must remain live and immutable for the
    /// lifetime of the returned reference.
    #[expect(unsafe_code)]
    pub const unsafe fn as_slice_unchecked(&self) -> &[T] {
        let ptr = self.as_ptr();
        if ptr.is_empty() {
            &[]
        } else {
            // SAFETY: caller's contract.
            unsafe { &*ptr }
        }
    }
}

/// A value that may be absent, laid out the same by every compiler: a byte
/// that says whether it is there, then the value. An `Option` has no such
/// guarantee unless the value has a spare bit pattern the language promises.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C, u8)]
pub enum ArenaOption<T> {
    #[default]
    None,
    Some(T),
}

impl<T> ArenaOption<T> {
    pub const fn as_option(&self) -> Option<&T> {
        match self {
            Self::None => None,
            Self::Some(value) => Some(value),
        }
    }

    pub const fn is_some(&self) -> bool {
        matches!(self, Self::Some(_))
    }
}

impl<T: Copy> ArenaOption<T> {
    pub const fn get(self) -> Option<T> {
        match self {
            Self::None => None,
            Self::Some(value) => Some(value),
        }
    }
}

impl<T> From<Option<T>> for ArenaOption<T> {
    fn from(option: Option<T>) -> Self {
        match option {
            None => Self::None,
            Some(value) => Self::Some(value),
        }
    }
}

/// One entry of an [`ArenaMap`]. Not a tuple, which the compiler lays out
/// as it likes.
#[derive(Clone, Copy, Debug, crate::Bake)]
#[repr(C)]
pub struct MapEntry<K, V> {
    pub key: K,
    pub value: V,
}

impl<K, V> From<(K, V)> for MapEntry<K, V> {
    fn from((key, value): (K, V)) -> Self {
        Self { key, value }
    }
}

// TODO: this is a terrible `O(n)` implementation that should be fixed
#[repr(transparent)]
pub struct ArenaMap<K, V>(ArenaList<MapEntry<K, V>>);

impl<K, V> ArenaMap<K, V> {
    pub const fn empty() -> Self {
        Self(ArenaList::empty())
    }

    pub const fn from_list(list: ArenaList<MapEntry<K, V>>) -> Self {
        Self(list)
    }

    pub const fn as_list(&self) -> &ArenaList<MapEntry<K, V>> {
        &self.0
    }

    pub const fn len(&self) -> u64 {
        self.0.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn entries<'a>(&'a self, arena: &'a PackageArena) -> Option<&'a [MapEntry<K, V>]> {
        arena.list_to_ref(&self.0)
    }

    /// Views the map entries as a slice without checking arena membership.
    ///
    /// # Safety
    ///
    /// The backing [`PackageArena`] must remain live and immutable for the
    /// lifetime of the returned reference.
    #[expect(unsafe_code)]
    pub const unsafe fn as_slice_unchecked(&self) -> &[MapEntry<K, V>] {
        // SAFETY: caller's contract.
        unsafe { self.0.as_slice_unchecked() }
    }
}

// Rust tests: where a list is in memory, and what an arena releases, cannot
// be observed from BAML. That each thing is released exactly once is checked
// by running them under Miri, which fails on a leak and on a second release.
#[cfg(test)]
mod tests {
    use std::{
        alloc::{Layout, alloc_zeroed, dealloc},
        cell::Cell,
        mem,
        panic::{self, AssertUnwindSafe},
        ptr::{self, NonNull},
    };

    use super::{ArenaDrop, ArenaList, ArenaStart, PackageArena};
    use crate::{BytesObject, ThinArc, ThinPtr};

    /// An arena whose contents are `DATA` zero bytes, and where its contents start.
    struct Arena(NonNull<u8>);

    impl Arena {
        const DATA: usize = 256;
        /// Where in the contents the list of drops is: room for three, at
        /// the end.
        const DROPS: usize = Self::DATA - 3 * mem::size_of::<ArenaDrop>();
        // More than the fields before the contents take up on any target.
        const LAYOUT: Layout = match Layout::from_size_align(128 + Self::DATA, 16) {
            Ok(layout) => layout,
            Err(_) => unreachable!(),
        };

        #[expect(unsafe_code)]
        fn new(cleanup: Option<unsafe fn(ThinPtr<PackageArena>)>) -> Self {
            // SAFETY: the layout has a non-zero size.
            let arena = Self(NonNull::new(unsafe { alloc_zeroed(Self::LAYOUT) }).unwrap());
            let wide = arena.wide();
            // SAFETY: the allocation is larger than an arena of this much
            // data, and nothing else refers to it yet.
            unsafe {
                (&raw mut (*wide).size).write(Self::DATA as u64);
                (&raw mut (*wide).cleanup).write(cleanup);
                (&raw mut (*wide).drops).write(ArenaList {
                    len: 0,
                    ptr: Some(ThinPtr::from_addr(
                        NonNull::new(arena.at::<ArenaDrop>(Self::DROPS))
                            .unwrap()
                            .cast(),
                    )),
                });
                assert!(Layout::for_value(&*wide).size() <= Self::LAYOUT.size());
            }
            arena
        }

        fn wide(&self) -> *mut PackageArena {
            ptr::slice_from_raw_parts_mut(self.0.cast::<ArenaStart>().as_ptr(), Self::DATA)
                as *mut PackageArena
        }

        #[expect(unsafe_code)]
        fn thin(&self) -> ThinPtr<PackageArena> {
            // SAFETY: `self.0` is the start of the `PackageArena` allocation.
            unsafe { ThinPtr::from_addr(self.0.cast()) }
        }

        #[expect(unsafe_code)]
        fn get(&self) -> &PackageArena {
            // SAFETY: written in `new`, and allocated for as long as `self`.
            unsafe { self.thin().as_ref().get() }
        }

        /// Where a `T` that is `offset` bytes into the contents goes.
        #[expect(unsafe_code)]
        fn at<T>(&self, offset: usize) -> *mut T {
            // SAFETY: only the address of the field is taken, and the
            // callers stay inside the contents.
            let place = unsafe { (&raw mut (*self.wide()).contents).cast::<u8>().add(offset) };
            let place = NonNull::new(place).unwrap().cast::<T>().as_ptr();
            assert!(place.is_aligned());
            place
        }

        /// Four numbers at the start of the contents.
        #[expect(unsafe_code)]
        fn numbers(&self) -> *mut u64 {
            let numbers = self.at::<u64>(0);
            for index in 0..4 {
                // SAFETY: inside the contents, which nothing else is using.
                unsafe { numbers.add(index).write(index as u64 + 1) }
            }
            numbers
        }

        fn free(self) {
            drop(Freed(self.0));
        }
    }

    /// Frees the memory of an arena when dropped.
    struct Freed(NonNull<u8>);

    impl Drop for Freed {
        #[expect(unsafe_code)]
        fn drop(&mut self) {
            // SAFETY: allocated in `Arena::new` with this layout.
            unsafe { dealloc(self.0.as_ptr(), Arena::LAYOUT) }
        }
    }

    fn list<T>(start: *mut T, len: u64) -> ArenaList<T> {
        ArenaList::for_test(NonNull::new(start).unwrap(), len)
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_list_is_in_an_arena_only_if_all_of_it_is() {
        let arena = Arena::new(None);
        let numbers = arena.numbers();
        let in_arena = |list: ArenaList<u64>| arena.get().list_to_ref(&list).map(<[u64]>::to_vec);

        assert_eq!(in_arena(list(numbers, 4)), Some(vec![1, 2, 3, 4]));
        // SAFETY: every address below is in the allocation.
        unsafe {
            assert_eq!(in_arena(list(numbers.add(2), 2)), Some(vec![3, 4]));
            // Starts in the arena and runs past its end.
            let last = numbers.byte_add(Arena::DATA - 8);
            assert_eq!(in_arena(list(last, 1)), Some(vec![0]));
            assert_eq!(in_arena(list(last, 2)), None);
            // Starts where the arena ends.
            assert_eq!(in_arena(list(numbers.byte_add(Arena::DATA), 1)), None);
            // Starts in the fields before the contents.
            assert_eq!(in_arena(list(numbers.sub(1), 2)), None);
            // In the arena, and not where a number can be.
            assert_eq!(in_arena(list(numbers.byte_add(1), 1)), None);
        }
        arena.free();
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_list_too_long_to_have_an_end_is_in_no_arena() {
        let arena = Arena::new(None);
        let numbers = arena.numbers();
        let in_arena = |list: ArenaList<u64>| arena.get().list_to_ref(&list).is_some();

        // Its size in bytes is more than a word counts.
        assert!(!in_arena(list(numbers, (1 << 61) + 1)));
        // Its size is counted, and where it would end is not.
        // SAFETY: the address is in the allocation.
        assert!(!in_arena(list(unsafe { numbers.add(1) }, u64::MAX / 8)));
        arena.free();
    }

    #[test]
    fn a_list_with_no_pointer_is_empty_whatever_it_counts() {
        let arena = Arena::new(None);
        for len in [0, 3] {
            let empty = ArenaList::<u64> { len, ptr: None };
            assert_eq!(empty.len(), 0);
            assert!(empty.is_empty());
            assert_eq!(arena.get().list_to_ref(&empty), Some(&[][..]));
        }
        assert!(!list(arena.numbers(), 1).is_empty());
        arena.free();
    }

    /// Says in `ORDER` that it was dropped.
    struct Noted(u8);

    thread_local! {
        /// What has been released, in the order it was.
        static ORDER: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
    }

    fn note(what: u8) {
        ORDER.with(|order| {
            let mut noted = order.take();
            noted.push(what);
            order.set(noted);
        });
    }

    impl Drop for Noted {
        fn drop(&mut self) {
            note(self.0);
            assert!(self.0 != 13, "thirteen does not go quietly");
        }
    }

    /// The cleanup of the arenas below: notes that it ran and frees the
    /// arena.
    #[expect(unsafe_code)]
    unsafe fn cleanup(arena: ThinPtr<PackageArena>) {
        note(u8::MAX);
        drop(Freed(arena.addr().cast()));
    }

    /// Writes `noted` into the arena at `at`, and registers a drop for them.
    #[expect(unsafe_code)]
    fn register_noted(arena: &Arena, at: usize, noted: &[u8]) {
        // SAFETY: `at` leaves room in the contents for the bytes before the
        // list of drops, the list has room for three, nothing else is using
        // the arena, and the bytes are registered once.
        unsafe {
            let first = arena.at::<Noted>(at);
            for (index, what) in noted.iter().enumerate() {
                first.add(index).write(Noted(*what));
            }
            PackageArena::push_drop(
                arena.thin(),
                ArenaDrop::list(NonNull::new(first).unwrap(), noted.len()),
            );
        }
    }

    #[test]
    #[expect(unsafe_code)]
    fn an_arena_releases_what_was_registered_and_is_then_freed() {
        ORDER.with(|order| order.set(Vec::new()));
        let arena = Arena::new(Some(cleanup));
        register_noted(&arena, 0, &[1, 2]);
        // An object that owns bytes outside the arena.
        let bytes = ThinArc::<[u8]>::from(&[7, 8][..]);
        // SAFETY: at 96 there is room in the contents for an object, at its
        // alignment, before the list of drops; nothing else is using the
        // arena.
        unsafe {
            let object = arena.at::<BytesObject>(96);
            object.write(BytesObject::from_arc(bytes.clone()));
            PackageArena::push_drop(
                arena.thin(),
                ArenaDrop::object(ThinPtr::from_addr(NonNull::new(object).unwrap().cast())),
            );
        }
        register_noted(&arena, 40, &[3]);
        assert_eq!(bytes.strong_count(), 2);

        // SAFETY: nothing refers into the arena, and it is released once.
        unsafe { PackageArena::release(arena.thin()) };

        // The last registered first, then the cleanup.
        assert_eq!(ORDER.with(Cell::take), [3, 1, 2, u8::MAX]);
        // The object in the arena gave up its bytes.
        assert_eq!(bytes.strong_count(), 1);
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_release_that_panics_does_not_stop_the_rest() {
        ORDER.with(|order| order.set(Vec::new()));
        let arena = Arena::new(Some(cleanup));
        register_noted(&arena, 0, &[1]);
        register_noted(&arena, 40, &[13]);
        register_noted(&arena, 80, &[2]);

        let thin = arena.thin();
        // SAFETY: nothing refers into the arena, and it is released once.
        let released = panic::catch_unwind(AssertUnwindSafe(|| unsafe {
            PackageArena::release(thin);
        }));

        assert!(released.is_err());
        assert_eq!(ORDER.with(Cell::take), [2, 13, 1, u8::MAX]);
    }
}

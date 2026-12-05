use std::{
    cell::UnsafeCell,
    ptr::{self, NonNull},
};

use crate::{Object, Ref, ThinPtr};

/// For static packages, they all share a single `'static` `PackageArena`.
/// For dynamic packages, each has its own `PackageArena` which is cleaned up when its package is.
#[repr(C, align(16))]
pub struct PackageArena {
    /// Size of `data` in bytes
    size: u64,
    /// Frees the arena: whatever allocated it provides this.
    /// `None` for the static package arena.
    ///
    /// Called only by [`PackageArena::release`], once what the arena holds
    /// has been released.
    cleanup: Option<unsafe fn(ThinPtr<PackageArena>)>,
    /// What in the arena owns something that is not in it, and so has to be
    /// released before the arena is freed. The one registered last is first.
    drops: Option<ThinPtr<ArenaDrop>>,
    // Cells, because what an arena holds is written while the arena is
    // borrowed: a lock in a declaration is taken, a value that the collector
    // moved is pointed at its new place.
    data: [UnsafeCell<u8>],
}

/// Aligned as an arena is, so that a pointer to a slice of these can be cast
/// to a pointer to an arena. The cast keeps the length of the slice and not
/// the type of its elements.
#[repr(align(16))]
struct ArenaStart;

impl PackageArena {
    /// Byte offset of `data` from the start of a [`PackageArena`].
    #[expect(unsafe_code)]
    pub const fn data_offset() -> usize {
        #[repr(C, align(16))]
        struct Scratch([u8; 64]);
        let scratch = Scratch([0; 64]);
        let base = &raw const scratch;
        let wide = ptr::slice_from_raw_parts(base.cast::<ArenaStart>(), 0) as *const Self;
        // SAFETY: only the address of `data` is taken, and the prefix fits inside `Scratch`.
        unsafe {
            (&raw const (*wide).data)
                .cast::<u8>()
                .offset_from_unsigned(base.cast::<u8>())
        }
    }

    /// Constructs a wide `*mut PackageArena` from an aligned base pointer and
    /// `data` byte length.
    pub const fn ptr_from_raw(base: NonNull<u8>, data_len: usize) -> *mut Self {
        ptr::slice_from_raw_parts_mut(base.cast::<ArenaStart>().as_ptr(), data_len) as *mut Self
    }

    /// Initializes the header fields (`size`, `cleanup`, `drops = None`) of a
    /// freshly allocated [`PackageArena`].
    ///
    /// # Safety
    ///
    /// - `ptr` must point to a 16-byte-aligned allocation of at least
    ///   `Self::data_offset() + size` bytes.
    /// - No other reference to the arena exists.
    #[expect(unsafe_code)]
    pub const unsafe fn init_header(
        ptr: *mut Self,
        size: u64,
        cleanup: Option<unsafe fn(ThinPtr<Self>)>,
    ) {
        // SAFETY: caller's contract.
        unsafe {
            (&raw mut (*ptr).size).write(size);
            (&raw mut (*ptr).cleanup).write(cleanup);
            (&raw mut (*ptr).drops).write(None);
        }
    }

    /// Size of `data` in bytes.
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Reads the `size` field from a [`ThinPtr<PackageArena>`].
    ///
    /// # Safety
    ///
    /// `arena` must point to an initialized [`PackageArena`] whose header is
    /// not concurrently being written.
    #[expect(unsafe_code)]
    pub const unsafe fn size_from_ptr(arena: ThinPtr<Self>) -> u64 {
        let prefix = Self::without_data(arena);
        // SAFETY: caller's contract.
        unsafe { (&raw const (*prefix).size).read() }
    }

    /// Returns a pointer to the first byte of `data` in `arena`.
    ///
    /// # Safety
    ///
    /// `arena` must point to an initialized [`PackageArena`].
    #[expect(unsafe_code)]
    pub const unsafe fn data_ptr(arena: ThinPtr<Self>) -> *mut u8 {
        let prefix = Self::without_data(arena);
        // SAFETY: only taking the address of the `data` field inside `arena`.
        unsafe { (&raw mut (*prefix).data).cast::<u8>() }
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
        let arena = self.data.as_ptr_range();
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

    /// Registers `node` as something to release before the arena is freed.
    ///
    /// # Safety
    ///
    /// - Nothing else is using the arena.
    /// - `node` is in the arena, was made by [`ArenaDrop::list`] or
    ///   [`ArenaDrop::object`] for something else that is in the arena, and
    ///   has not been registered before.
    #[expect(unsafe_code)]
    pub unsafe fn register_drop(arena: ThinPtr<Self>, node: ThinPtr<ArenaDrop>) {
        let arena = Self::without_data(arena);
        // SAFETY: by the caller's contract the arena and the node are this
        // call's alone.
        unsafe {
            let drops = &raw mut (*arena).drops;
            (&raw mut (*node.addr().cast::<ArenaDrop>().as_ptr()).next).write(drops.read());
            drops.write(Some(node));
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
        let prefix = Self::without_data(arena);
        // SAFETY: by the caller's contract the arena is this call's alone.
        let (next, cleanup) = unsafe {
            (
                (&raw mut (*prefix).drops).replace(None),
                (&raw const (*prefix).cleanup).read(),
            )
        };
        // Dropped once everything has been released, and also if one release
        // panics: the rest are then released as the panic unwinds, and the
        // arena is freed either way.
        let mut pending = Pending {
            next,
            arena,
            cleanup,
        };
        while let Some(node) = pending.take() {
            // SAFETY: registered for something in the arena that nothing has
            // released, and taken off the list before it is run.
            unsafe { (node.release)(node.target, node.len) }
        }
    }

    /// A pointer to the arena with none of its data: its other fields are
    /// reached through it.
    const fn without_data(arena: ThinPtr<Self>) -> *mut Self {
        ptr::slice_from_raw_parts_mut(arena.addr().cast::<ArenaStart>().as_ptr(), 0) as *mut Self
    }
}

impl<'h> Ref<'h, PackageArena> {
    /// The arena with its data: a thin reference has no length for it.
    #[expect(unsafe_code)]
    pub fn get(self) -> &'h PackageArena {
        let start = self.addr().cast::<ArenaStart>().as_ptr().cast_const();
        // SAFETY: this refers to an arena that is allocated for all of
        // `'h`, and its size is the length of its data.
        unsafe {
            let size = (&raw const (*(ptr::slice_from_raw_parts(start, 0) as *const PackageArena))
                .size)
                .read();
            let size = usize::try_from(size)
                .unwrap_or_else(|_| unreachable!("the data of an arena is in memory"));
            &*(ptr::slice_from_raw_parts(start, size) as *const PackageArena)
        }
    }
}

/// What is left to release of an arena, and the arena to free after it.
struct Pending {
    next: Option<ThinPtr<ArenaDrop>>,
    arena: ThinPtr<PackageArena>,
    cleanup: Option<unsafe fn(ThinPtr<PackageArena>)>,
}

impl Pending {
    /// Takes the next thing to release off the list.
    #[expect(unsafe_code)]
    fn take(&mut self) -> Option<ArenaDrop> {
        // SAFETY: a registered node is in the arena, which is not freed
        // before this is dropped.
        let node = unsafe { self.next?.addr().cast::<ArenaDrop>().read() };
        self.next = node.next;
        Some(node)
    }
}

impl Drop for Pending {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        while let Some(node) = self.take() {
            // SAFETY: as in `PackageArena::release`.
            unsafe { (node.release)(node.target, node.len) }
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
/// [`PackageArena::register_drop`].
#[derive(Clone, Copy)]
#[repr(C)]
pub struct ArenaDrop {
    /// The one registered before this one.
    next: Option<ThinPtr<ArenaDrop>>,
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
            next: None,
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
            next: None,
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

// TODO: this is a terrible `O(n)` implementation that should be fixed
#[repr(transparent)]
pub struct ArenaMap<K, V>(ArenaList<(K, V)>);

impl<K, V> ArenaMap<K, V> {
    pub const fn empty() -> Self {
        Self(ArenaList::empty())
    }

    pub const fn from_list(list: ArenaList<(K, V)>) -> Self {
        Self(list)
    }

    pub const fn as_list(&self) -> &ArenaList<(K, V)> {
        &self.0
    }

    pub const fn len(&self) -> u64 {
        self.0.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn entries<'a>(&'a self, arena: &'a PackageArena) -> Option<&'a [(K, V)]> {
        arena.list_to_ref(&self.0)
    }

    /// Views the map entries as a slice without checking arena membership.
    ///
    /// # Safety
    ///
    /// The backing [`PackageArena`] must remain live and immutable for the
    /// lifetime of the returned reference.
    #[expect(unsafe_code)]
    pub const unsafe fn as_slice_unchecked(&self) -> &[(K, V)] {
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
    use crate::{BytesObject, Object, ObjectHeader, ObjectLayout, ThinArc, ThinPtr};

    /// An arena whose data is `DATA` zero bytes, and where its data starts.
    struct Arena(NonNull<u8>);

    impl Arena {
        const DATA: usize = 192;
        // More than the fields before the data take up on any target.
        const LAYOUT: Layout = match Layout::from_size_align(64 + Self::DATA, 16) {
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
            // SAFETY: a `ThinPtr` is a transparent wrapper of the address.
            unsafe { mem::transmute::<NonNull<u8>, ThinPtr<PackageArena>>(self.0) }
        }

        #[expect(unsafe_code)]
        fn get(&self) -> &PackageArena {
            // SAFETY: written in `new`, and allocated for as long as `self`.
            unsafe { self.thin().as_ref().get() }
        }

        /// Where a `T` that is `offset` bytes into the data goes.
        #[expect(unsafe_code)]
        fn at<T>(&self, offset: usize) -> *mut T {
            // SAFETY: only the address of the field is taken, and the
            // callers stay inside the data.
            let place = unsafe { (&raw mut (*self.wide()).data).cast::<u8>().add(offset) };
            let place = NonNull::new(place).unwrap().cast::<T>().as_ptr();
            assert!(place.is_aligned());
            place
        }

        /// Four numbers at the start of the data.
        #[expect(unsafe_code)]
        fn numbers(&self) -> *mut u64 {
            let numbers = self.at::<u64>(0);
            for index in 0..4 {
                // SAFETY: inside the data, which nothing else is using.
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
            // Starts in the fields before the data.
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

    /// Writes `noted` and a node for them into the arena at `at`, and
    /// registers the node.
    #[expect(unsafe_code)]
    fn register_noted(arena: &Arena, at: usize, noted: &[u8]) {
        // SAFETY: `at` leaves room in the data for a node and the bytes,
        // nothing else is using the arena, and the node is registered once.
        unsafe {
            let node = arena.at::<ArenaDrop>(at);
            let first = node.add(1).cast::<Noted>();
            for (index, what) in noted.iter().enumerate() {
                first.add(index).write(Noted(*what));
            }
            node.write(ArenaDrop::list(NonNull::new(first).unwrap(), noted.len()));
            PackageArena::register_drop(
                arena.thin(),
                mem::transmute::<*mut ArenaDrop, ThinPtr<ArenaDrop>>(node),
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
        // SAFETY: at 96 there is room in the data for a node and an object
        // after it, at the alignment of each; nothing else is using the
        // arena.
        unsafe {
            let node = arena.at::<ArenaDrop>(96);
            let object = arena.at::<BytesObject>(96 + 40);
            object.write(BytesObject {
                header: ObjectHeader::new(ObjectLayout::Bytes),
                len: 2,
                text: Some(bytes.clone()),
            });
            node.write(ArenaDrop::object(mem::transmute::<
                *mut BytesObject,
                ThinPtr<Object>,
            >(object)));
            PackageArena::register_drop(
                arena.thin(),
                mem::transmute::<*mut ArenaDrop, ThinPtr<ArenaDrop>>(node),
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

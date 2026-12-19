use std::{
    cell::UnsafeCell,
    ops::Range,
    ptr::{self, NonNull},
};

use crate::{Object, ObjectTail, Ref, ThinAccess, ThinPtr};

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct PackageArena {
    pub size: u64,
    cleanup: Option<unsafe fn(ThinPtr<PackageArena>)>,
    pub drops: ArenaList<ArenaDrop>,
    pub sections: ArenaSections,
    pub contents: [UnsafeCell<u8>],
}

#[expect(unsafe_code)]
unsafe impl ObjectTail for PackageArena {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.size
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ArenaSection {
    pub offset: u64,
    pub len: u64,
}

impl ArenaSection {
    pub fn range_in(self, arena: ThinPtr<PackageArena>) -> Range<usize> {
        let to_usize =
            |n: u64| usize::try_from(n).unwrap_or_else(|_| unreachable!("an arena is in memory"));
        let start = arena.addr().as_ptr().addr() + to_usize(self.offset);
        start..start + to_usize(self.len)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ImageExtents {
    pub read_only: u64,
    pub text: u64,
    pub data: u64,
}

impl ImageExtents {
    pub const MAX_ALIGN: u64 = 4096;

    pub const MAX_PAGE: u64 = 65536;

    pub const fn read_only_before_text(self) -> Option<u64> {
        self.read_only.checked_next_multiple_of(Self::MAX_ALIGN)
    }

    pub const fn data_after_text(self) -> Option<u64> {
        self.text.checked_next_multiple_of(Self::MAX_PAGE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ArenaSections {
    pub read_only: ArenaSection,
    pub text: ArenaSection,
    pub data: ArenaSection,
}

#[repr(align(16))]
struct ArenaStart;

impl PackageArena {
    #[expect(unsafe_code)]
    pub const fn contents_offset() -> usize {
        #[repr(C, align(16))]
        struct Scratch([u8; 128]);
        let scratch = Scratch([0; 128]);
        let base = &raw const scratch;
        let wide = ptr::slice_from_raw_parts(base.cast::<ArenaStart>(), 0) as *const Self;
        unsafe {
            (&raw const (*wide).contents)
                .cast::<u8>()
                .offset_from_unsigned(base.cast::<u8>())
        }
    }

    pub const fn ptr_from_raw(base: NonNull<u8>, contents_len: usize) -> *mut Self {
        ptr::slice_from_raw_parts_mut(base.cast::<ArenaStart>().as_ptr(), contents_len) as *mut Self
    }

    #[expect(unsafe_code)]
    pub const unsafe fn init_header(
        ptr: *mut Self,
        size: u64,
        cleanup: Option<unsafe fn(ThinPtr<Self>)>,
        sections: ArenaSections,
        drops: Option<NonNull<ArenaDrop>>,
    ) {
        unsafe {
            (&raw mut (*ptr).size).write(size);
            (&raw mut (*ptr).cleanup).write(cleanup);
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

    #[expect(unsafe_code)]
    pub fn list_to_ref<'a, T>(&'a self, list: &'a ArenaList<T>) -> Option<&'a [T]> {
        let list = list.as_ptr();
        if list.is_empty() {
            return Some(&[]);
        }
        let arena = self.contents.as_ptr_range();
        let list_start = list.cast::<u8>().addr();
        let list_size = ::core::mem::size_of::<T>().checked_mul(list.len())?;
        let list_end = list_start.checked_add(list_size)?;

        if arena.start.addr() <= list_start
            && list_end <= arena.end.addr()
            && list.cast::<T>().is_aligned()
        {
            let first = arena.start.with_addr(list_start).cast::<T>();
            Some(unsafe { &*ptr::slice_from_raw_parts(first, list.len()) })
        } else {
            None
        }
    }

    #[expect(unsafe_code)]
    pub unsafe fn push_drop(arena: ThinPtr<Self>, drop: ArenaDrop) {
        let arena = Self::without_contents(arena);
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

    #[expect(unsafe_code)]
    pub unsafe fn release(arena: ThinPtr<Self>) {
        let fields = unsafe { arena.as_ref() };
        let (drops, cleanup) = (fields.drops().as_ptr(), *fields.cleanup());
        let mut pending = Pending {
            first: drops.cast::<ArenaDrop>(),
            remaining: drops.len(),
            arena,
            cleanup,
        };
        while let Some(drop) = pending.take() {
            unsafe { (drop.release)(drop.target, drop.len) }
        }
    }

    const fn without_contents(arena: ThinPtr<Self>) -> *mut Self {
        ptr::slice_from_raw_parts_mut(arena.addr().cast::<ArenaStart>().as_ptr(), 0) as *mut Self
    }
}

impl<'h> Ref<'h, PackageArena> {
    #[expect(unsafe_code)]
    pub fn get(self) -> &'h PackageArena {
        let start = self.addr().cast::<ArenaStart>().as_ptr().cast_const();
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

struct Pending {
    first: *const ArenaDrop,
    remaining: usize,
    arena: ThinPtr<PackageArena>,
    cleanup: Option<unsafe fn(ThinPtr<PackageArena>)>,
}

impl Pending {
    #[expect(unsafe_code)]
    fn take(&mut self) -> Option<ArenaDrop> {
        self.remaining = self.remaining.checked_sub(1)?;
        Some(unsafe { self.first.add(self.remaining).read() })
    }
}

impl Drop for Pending {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        while let Some(drop) = self.take() {
            unsafe { (drop.release)(drop.target, drop.len) }
        }
        if let Some(cleanup) = self.cleanup {
            unsafe { cleanup(self.arena) }
        }
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
pub struct ArenaDrop {
    release: unsafe fn(NonNull<()>, usize),
    target: NonNull<()>,
    len: usize,
}

impl ArenaDrop {
    #[expect(unsafe_code)]
    pub const unsafe fn list<T>(first: NonNull<T>, len: usize) -> Self {
        unsafe fn release<T>(first: NonNull<()>, len: usize) {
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

    #[expect(unsafe_code)]
    pub const unsafe fn object(object: ThinPtr<Object>) -> Self {
        unsafe fn release(object: NonNull<()>, _len: usize) {
            unsafe { ThinPtr::<Object>::from_addr(object).as_mut().entomb() }
        }

        Self {
            release,
            target: object.addr(),
            len: 0,
        }
    }
}

#[repr(C)]
pub struct ArenaList<T> {
    len: u64,
    ptr: Option<ThinPtr<[T]>>,
}

impl<T> ArenaList<T> {
    pub(crate) const LEN_OFFSET: usize = ::core::mem::offset_of!(Self, len);
    pub(crate) const POINTER_OFFSET: usize = ::core::mem::offset_of!(Self, ptr);

    pub const fn empty() -> Self {
        Self { len: 0, ptr: None }
    }

    #[expect(unsafe_code)]
    pub const unsafe fn from_raw_parts(first: NonNull<T>, len: u64) -> Self {
        if len == 0 {
            Self::empty()
        } else {
            Self {
                len,
                ptr: Some(unsafe { ThinPtr::from_addr(first.cast()) }),
            }
        }
    }

    #[cfg(test)]
    #[expect(unsafe_code)]
    pub(crate) const fn for_test(first: NonNull<T>, len: u64) -> Self {
        Self {
            len,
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

    #[expect(unsafe_code)]
    pub const unsafe fn as_slice_unchecked(&self) -> &[T] {
        let ptr = self.as_ptr();
        if ptr.is_empty() {
            &[]
        } else {
            unsafe { &*ptr }
        }
    }
}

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

    #[expect(unsafe_code)]
    pub const unsafe fn as_slice_unchecked(&self) -> &[MapEntry<K, V>] {
        unsafe { self.0.as_slice_unchecked() }
    }
}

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

    struct Arena(NonNull<u8>);

    impl Arena {
        const DATA: usize = 256;
        const DROPS: usize = Self::DATA - 3 * mem::size_of::<ArenaDrop>();
        const LAYOUT: Layout = match Layout::from_size_align(128 + Self::DATA, 16) {
            Ok(layout) => layout,
            Err(_) => unreachable!(),
        };

        #[expect(unsafe_code)]
        fn new(cleanup: Option<unsafe fn(ThinPtr<PackageArena>)>) -> Self {
            let arena = Self(NonNull::new(unsafe { alloc_zeroed(Self::LAYOUT) }).unwrap());
            let wide = arena.wide();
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
            unsafe { ThinPtr::from_addr(self.0.cast()) }
        }

        #[expect(unsafe_code)]
        fn get(&self) -> &PackageArena {
            unsafe { self.thin().as_ref().get() }
        }

        #[expect(unsafe_code)]
        fn at<T>(&self, offset: usize) -> *mut T {
            let place = unsafe { (&raw mut (*self.wide()).contents).cast::<u8>().add(offset) };
            let place = NonNull::new(place).unwrap().cast::<T>().as_ptr();
            assert!(place.is_aligned());
            place
        }

        #[expect(unsafe_code)]
        fn numbers(&self) -> *mut u64 {
            let numbers = self.at::<u64>(0);
            for index in 0..4 {
                unsafe { numbers.add(index).write(index as u64 + 1) }
            }
            numbers
        }

        fn free(self) {
            drop(Freed(self.0));
        }
    }

    struct Freed(NonNull<u8>);

    impl Drop for Freed {
        #[expect(unsafe_code)]
        fn drop(&mut self) {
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
        unsafe {
            assert_eq!(in_arena(list(numbers.add(2), 2)), Some(vec![3, 4]));
            let last = numbers.byte_add(Arena::DATA - 8);
            assert_eq!(in_arena(list(last, 1)), Some(vec![0]));
            assert_eq!(in_arena(list(last, 2)), None);
            assert_eq!(in_arena(list(numbers.byte_add(Arena::DATA), 1)), None);
            assert_eq!(in_arena(list(numbers.sub(1), 2)), None);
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

        assert!(!in_arena(list(numbers, (1 << 61) + 1)));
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

    struct Noted(u8);

    thread_local! {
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

    #[expect(unsafe_code)]
    unsafe fn cleanup(arena: ThinPtr<PackageArena>) {
        note(u8::MAX);
        drop(Freed(arena.addr().cast()));
    }

    #[expect(unsafe_code)]
    fn register_noted(arena: &Arena, at: usize, noted: &[u8]) {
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
        let bytes = ThinArc::<[u8]>::from(&[7, 8][..]);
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

        unsafe { PackageArena::release(arena.thin()) };

        assert_eq!(ORDER.with(Cell::take), [3, 1, 2, u8::MAX]);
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
        let released = panic::catch_unwind(AssertUnwindSafe(|| unsafe {
            PackageArena::release(thin);
        }));

        assert!(released.is_err());
        assert_eq!(ORDER.with(Cell::take), [2, 13, 1, u8::MAX]);
    }
}

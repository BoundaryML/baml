use std::{
    alloc::{self, Layout},
    fmt,
    marker::PhantomData,
    mem,
    ops::{Deref, DerefMut},
    ptr::{self, NonNull},
    sync::atomic::{self, AtomicU64, Ordering},
};

use ptr_meta::Pointee;

use crate::{AbiAtomicPtr, AbiSlot};

#[repr(transparent)]
pub struct ThinPtr<T: ?Sized>(AbiSlot<NonNull<PhantomData<T>>>);
impl<T: ?Sized> Clone for ThinPtr<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Copy for ThinPtr<T> {}

#[repr(transparent)]
pub struct AtomicOptionThinPtr<T: ?Sized> {
    address: AbiAtomicPtr<()>,
    points_at: PhantomData<ThinPtr<T>>,
}

impl<T: ?Sized> AtomicOptionThinPtr<T> {
    pub const fn none() -> Self {
        Self {
            address: AbiAtomicPtr::null(),
            points_at: PhantomData,
        }
    }

    pub fn load(&self) -> Option<ThinPtr<T>> {
        let address = self.address.load(Ordering::Acquire);
        NonNull::new(address).map(ThinPtr::from_nn)
    }

    pub fn replace(
        &self,
        current: Option<ThinPtr<T>>,
        new: ThinPtr<T>,
    ) -> Result<(), Option<ThinPtr<T>>> {
        self.replace_option(current, Some(new))
    }

    pub fn replace_option(
        &self,
        current: Option<ThinPtr<T>>,
        new: Option<ThinPtr<T>>,
    ) -> Result<(), Option<ThinPtr<T>>> {
        let current = current.map_or(ptr::null_mut(), |pointer| pointer.addr().as_ptr());
        let new = new.map_or(ptr::null_mut(), |pointer| pointer.addr().as_ptr());
        self.address
            .compare_exchange(current, new, Ordering::AcqRel, Ordering::Acquire)
            .map(drop)
            .map_err(|found| NonNull::new(found).map(ThinPtr::from_nn))
    }
}

impl<T: ?Sized> PartialEq for ThinPtr<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<T: ?Sized> Eq for ThinPtr<T> {}
impl<T: ?Sized> fmt::Debug for ThinPtr<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ThinPtr").field(&self.0).finish()
    }
}

#[expect(unsafe_code)]
unsafe impl<T: ?Sized> Send for ThinPtr<T> {}
#[expect(unsafe_code)]
unsafe impl<T: ?Sized> Sync for ThinPtr<T> {}

impl<T: ?Sized> ThinPtr<T> {
    const fn from_nn<U>(ptr: NonNull<U>) -> Self {
        Self(AbiSlot::new(ptr.cast()))
    }

    const fn nn(self) -> NonNull<PhantomData<T>> {
        self.0.get()
    }

    #[expect(unsafe_code)]
    pub const unsafe fn from_addr(addr: NonNull<()>) -> Self {
        Self::from_nn(addr)
    }

    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn from_raw_addr(addr: *const u8) -> Option<Self> {
        NonNull::new(addr.cast_mut().cast::<()>()).map(|nn| unsafe { Self::from_addr(nn) })
    }

    #[expect(unsafe_code)]
    pub const unsafe fn cast<C: ?Sized>(self) -> ThinPtr<C> {
        ThinPtr::from_nn(self.nn())
    }

    #[expect(unsafe_code)]
    pub const unsafe fn as_ref<'h>(self) -> Ref<'h, T> {
        Ref(self.nn().cast())
    }

    #[expect(unsafe_code)]
    pub const unsafe fn as_mut<'h>(self) -> Mut<'h, T> {
        Mut(self.nn().cast())
    }

    pub const fn addr(self) -> NonNull<()> {
        self.nn().cast()
    }
}

#[repr(transparent)]
pub struct Ref<'h, T: ?Sized>(NonNull<PhantomData<&'h T>>);
impl<T: ?Sized> Clone for Ref<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Copy for Ref<'_, T> {}

impl<'h, T: ?Sized> Ref<'h, T> {
    #[expect(unsafe_code)]
    pub const unsafe fn cast<C: ?Sized>(self) -> Ref<'h, C> {
        Ref(self.0.cast())
    }

    pub const fn addr(self) -> NonNull<()> {
        self.0.cast()
    }
}

#[repr(transparent)]
pub struct Mut<'h, T: ?Sized>(NonNull<PhantomData<&'h mut T>>);

impl<T: ?Sized> Mut<'_, T> {
    pub const fn addr(&self) -> NonNull<()> {
        self.0.cast()
    }

    pub const fn as_ref(&self) -> Ref<'_, T> {
        Ref(self.0.cast())
    }
}

#[repr(transparent)]
pub struct ThinArc<T: Pointee + ?Sized>(ThinPtr<ThinArcInner<T>>);

#[repr(C)]
struct ThinArcHeader<M> {
    strong: AtomicU64,
    metadata: M,
}

pub const THIN_ARC_BYTES_DATA_OFFSET: usize = size_of::<ThinArcHeader<usize>>();

pub const THIN_ARC_STRONG_OFFSET: usize = ::core::mem::offset_of!(ThinArcHeader<usize>, strong);

#[repr(C)]
struct ThinArcInner<T: Pointee + ?Sized> {
    header: ThinArcHeader<T::Metadata>,
    data: T,
}

struct Allocation {
    start: NonNull<u8>,
    layout: Layout,
}

impl Drop for Allocation {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        unsafe { alloc::dealloc(self.start.as_ptr(), self.layout) }
    }
}

impl<T> ThinArc<T> {
    #[expect(unsafe_code)]
    pub fn new(data: T) -> Self {
        unsafe { Self::new_with((), Layout::new::<T>(), |uninit| uninit.write(data)) }
    }
}

impl ThinArc<[u8]> {
    #[expect(unsafe_code)]
    pub fn try_zeroed(len: usize) -> Option<Self> {
        let layout = Layout::array::<u8>(len).ok()?;
        unsafe { Self::try_new_with(len, layout, |bytes| bytes.cast::<u8>().write_bytes(0, len)) }
            .ok()
    }
}

impl<T: Pointee + ?Sized> ThinArc<T> {
    const MAX_STRONG: u64 = u64::MAX / 2;

    #[expect(unsafe_code)]
    pub unsafe fn new_with(
        metadata: T::Metadata,
        layout: Layout,
        init: impl FnOnce(*mut T),
    ) -> Self {
        unsafe { Self::try_new_with(metadata, layout, init) }
            .unwrap_or_else(|layout| alloc::handle_alloc_error(layout))
    }

    #[expect(unsafe_code)]
    unsafe fn try_new_with(
        metadata: T::Metadata,
        layout: Layout,
        init: impl FnOnce(*mut T),
    ) -> Result<Self, Layout> {
        let Ok((inner_layout, _)) = Layout::new::<ThinArcHeader<T::Metadata>>().extend(layout)
        else {
            return Err(layout);
        };
        let inner_layout = inner_layout.pad_to_align();
        let Some(start) = NonNull::new(unsafe { alloc::alloc(inner_layout) }) else {
            return Err(inner_layout);
        };
        let allocation = Allocation {
            start,
            layout: inner_layout,
        };
        let inner = Self::widen(start.cast(), metadata);
        unsafe {
            (&raw mut (*inner).header).write(ThinArcHeader {
                strong: AtomicU64::new(1),
                metadata,
            });
            init(&raw mut (*inner).data);
            debug_assert_eq!(Layout::for_value(&*inner), inner_layout);
        }
        mem::forget(allocation);
        Ok(Self(ThinPtr::from_nn(start)))
    }

    #[expect(unsafe_code)]
    unsafe fn copy_of(value: &T) -> Self {
        let source = ptr::from_ref(value);
        unsafe {
            Self::new_with(
                ptr_meta::metadata(source),
                Layout::for_value(value),
                |uninit| {
                    ptr::copy_nonoverlapping(
                        source.cast::<u8>(),
                        uninit.cast::<u8>(),
                        size_of_val(value),
                    );
                },
            )
        }
    }

    fn widen(
        start: NonNull<ThinArcHeader<T::Metadata>>,
        metadata: T::Metadata,
    ) -> *mut ThinArcInner<T> {
        ptr_meta::from_raw_parts_mut::<T>(start.as_ptr().cast(), metadata) as *mut ThinArcInner<T>
    }

    fn header(&self) -> NonNull<ThinArcHeader<T::Metadata>> {
        self.0.nn().cast()
    }

    #[cfg(test)]
    pub(crate) fn strong_count(&self) -> u64 {
        self.strong().load(Ordering::Relaxed)
    }

    #[expect(unsafe_code)]
    fn strong(&self) -> &AtomicU64 {
        unsafe { &(*self.header().as_ptr()).strong }
    }

    #[expect(unsafe_code)]
    fn inner(&self) -> *mut ThinArcInner<T> {
        let header = self.header();
        let metadata = unsafe { (&raw const (*header.as_ptr()).metadata).read() };
        Self::widen(header, metadata)
    }

    #[inline]
    pub fn is_unique(&self) -> bool {
        self.strong().load(Ordering::Acquire) == 1
    }

    #[inline]
    pub fn into_raw(this: Self) -> NonNull<core::ffi::c_void> {
        let ptr = this.0.nn().cast::<core::ffi::c_void>();
        mem::forget(this);
        ptr
    }

    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn from_raw(ptr: NonNull<core::ffi::c_void>) -> Self {
        Self(ThinPtr::from_nn(ptr))
    }

    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn clone_from_raw(ptr: NonNull<core::ffi::c_void>) -> Self {
        let header: NonNull<ThinArcHeader<T::Metadata>> = ptr.cast();
        let strong = unsafe { &(*header.as_ptr()).strong };
        if strong.fetch_add(1, Ordering::Relaxed) > Self::MAX_STRONG {
            std::process::abort();
        }
        Self(ThinPtr::from_nn(ptr))
    }

    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn is_unique_raw(ptr: NonNull<core::ffi::c_void>) -> bool {
        let header: NonNull<ThinArcHeader<T::Metadata>> = ptr.cast();
        unsafe { (*header.as_ptr()).strong.load(Ordering::Acquire) == 1 }
    }

    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn data_ptr_from_raw(ptr: NonNull<core::ffi::c_void>) -> *mut T {
        let header: NonNull<ThinArcHeader<T::Metadata>> = ptr.cast();
        let metadata = unsafe { (&raw const (*header.as_ptr()).metadata).read() };
        let inner = Self::widen(header, metadata);
        unsafe { &raw mut (*inner).data }
    }

    #[expect(unsafe_code)]
    pub fn get_mut(this: &mut Self) -> Option<&mut T> {
        if this.is_unique() {
            Some(unsafe { &mut (*this.inner()).data })
        } else {
            None
        }
    }
}

impl From<&str> for ThinArc<str> {
    #[expect(unsafe_code)]
    fn from(text: &str) -> Self {
        unsafe { Self::copy_of(text) }
    }
}

impl<T: Copy> From<&[T]> for ThinArc<[T]> {
    #[expect(unsafe_code)]
    fn from(slice: &[T]) -> Self {
        unsafe { Self::copy_of(slice) }
    }
}

impl<T: Pointee + ?Sized> Deref for ThinArc<T> {
    type Target = T;

    #[expect(unsafe_code)]
    fn deref(&self) -> &T {
        unsafe { &(*self.inner()).data }
    }
}

impl<T: Pointee + ?Sized> Clone for ThinArc<T> {
    fn clone(&self) -> Self {
        if self.strong().fetch_add(1, Ordering::Relaxed) > Self::MAX_STRONG {
            std::process::abort();
        }
        Self(self.0)
    }
}

impl<T: Pointee + ?Sized> Drop for ThinArc<T> {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        if self.strong().fetch_sub(1, Ordering::Release) != 1 {
            return;
        }
        atomic::fence(Ordering::Acquire);
        let inner = self.inner();
        unsafe {
            let _allocation = Allocation {
                start: self.0.nn().cast(),
                layout: Layout::for_value(&*inner),
            };
            ptr::drop_in_place(&raw mut (*inner).data);
        }
    }
}

#[expect(unsafe_code)]
unsafe impl<T: Pointee + Send + Sync + ?Sized> Send for ThinArc<T> {}
#[expect(unsafe_code)]
unsafe impl<T: Pointee + Send + Sync + ?Sized> Sync for ThinArc<T> {}

#[expect(unsafe_code)]
pub unsafe trait WritableLayout {}

impl<T> Deref for Mut<'_, T> {
    type Target = T;

    #[expect(unsafe_code)]
    fn deref(&self) -> &T {
        unsafe { self.0.cast().as_ref() }
    }
}

impl<T: WritableLayout> DerefMut for Mut<'_, T> {
    #[expect(unsafe_code)]
    fn deref_mut(&mut self) -> &mut T {
        unsafe { self.0.cast().as_mut() }
    }
}

impl<'h, T> Deref for Ref<'h, T> {
    type Target = T;

    #[expect(unsafe_code)]
    fn deref(&self) -> &'h T {
        unsafe { self.0.cast().as_ref() }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        alloc::Layout,
        panic::{self, AssertUnwindSafe},
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    };

    use ptr_meta::Pointee;

    use super::ThinArc;

    struct Counted<'a>(&'a AtomicUsize);
    impl Drop for Counted<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn is_one_word_wide() {
        assert_eq!(size_of::<ThinArc<u8>>(), 8);
        assert_eq!(size_of::<ThinArc<str>>(), 8);
        assert_eq!(size_of::<ThinArc<[u64]>>(), 8);
        assert_eq!(size_of::<Option<ThinArc<str>>>(), 8);
    }

    #[test]
    #[expect(unsafe_code)]
    fn bytes_start_at_the_published_offset() {
        let raw = ThinArc::into_raw(ThinArc::<[u8]>::from(&[1_u8, 2, 3][..]));
        let data = unsafe { ThinArc::<[u8]>::data_ptr_from_raw(raw) };
        assert_eq!(
            data.cast::<u8>() as usize - raw.as_ptr() as usize,
            super::THIN_ARC_BYTES_DATA_OFFSET
        );
        drop(unsafe { ThinArc::<[u8]>::from_raw(raw) });
    }

    #[test]
    fn clones_share_one_value() {
        let first = ThinArc::new(7_u64);
        let second = first.clone();
        assert_eq!((*first, *second), (7, 7));
        assert!(std::ptr::eq(&raw const *first, &raw const *second));
    }

    #[test]
    fn str_keeps_its_length() {
        for text in ["", "a", "hello world", "żółw 🐑"] {
            let first = ThinArc::<str>::from(text);
            let second = first.clone();
            drop(first);
            assert_eq!(&*second, text);
        }
    }

    #[test]
    fn slice_keeps_its_length() {
        let empty = ThinArc::<[u32]>::from(&[][..]);
        assert!(empty.is_empty());
        let numbers = ThinArc::<[u32]>::from(&[1, 2, 3][..]);
        assert_eq!(*numbers, [1, 2, 3]);
    }

    #[test]
    fn data_is_at_its_alignment() {
        #[derive(Clone, Copy)]
        #[repr(align(64))]
        struct Wide {
            byte: u8,
        }

        let one = ThinArc::new(Wide { byte: 1 });
        assert!((&raw const *one).is_aligned());
        assert_eq!(one.byte, 1);
        let many = ThinArc::<[Wide]>::from(&[Wide { byte: 1 }, Wide { byte: 2 }][..]);
        assert!(many.as_ptr().is_aligned());
        assert_eq!(many[1].byte, 2);
    }

    #[test]
    fn value_is_dropped_with_the_last_reference() {
        let drops = AtomicUsize::new(0);
        let first = ThinArc::new(Counted(&drops));
        let second = first.clone();
        drop(first);
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        drop(second);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }

    #[test]
    #[expect(unsafe_code)]
    fn unsized_value_written_in_place_is_dropped() {
        let drops = AtomicUsize::new(0);
        let layout = Layout::array::<Counted<'_>>(3).unwrap();
        let values = unsafe {
            ThinArc::<[Counted<'_>]>::new_with(3, layout, |uninit| {
                for index in 0..3 {
                    uninit
                        .cast::<Counted<'_>>()
                        .add(index)
                        .write(Counted(&drops));
                }
            })
        };
        assert_eq!(values.len(), 3);
        drop(values.clone());
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        drop(values);
        assert_eq!(drops.load(Ordering::Relaxed), 3);
    }

    #[test]
    #[expect(unsafe_code)]
    fn struct_that_ends_in_a_str() {
        #[derive(Pointee)]
        #[repr(C)]
        struct Text {
            char_len: usize,
            text: str,
        }

        let source = "żółw";
        let layout = Layout::new::<usize>()
            .extend(Layout::for_value(source))
            .unwrap()
            .0
            .pad_to_align();
        let text = unsafe {
            ThinArc::<Text>::new_with(source.len(), layout, |uninit| {
                (&raw mut (*uninit).char_len).write(source.chars().count());
                (&raw mut (*uninit).text)
                    .cast::<u8>()
                    .copy_from_nonoverlapping(source.as_ptr(), source.len());
            })
        };
        assert_eq!(text.char_len, 4);
        assert_eq!(&text.text, source);
    }

    #[test]
    fn clones_are_dropped_on_other_threads() {
        let drops = AtomicUsize::new(0);
        let value = ThinArc::new(Counted(&drops));
        thread::scope(|scope| {
            for _ in 0..4 {
                let value = value.clone();
                scope.spawn(move || {
                    for _ in 0..50 {
                        drop(value.clone());
                    }
                });
            }
        });
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        drop(value);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn the_last_reference_is_dropped_while_another_thread_has_just_written() {
        for _ in 0..8 {
            let first = ThinArc::new(AtomicUsize::new(0));
            let second = first.clone();
            let worker = thread::spawn(move || {
                second.store(7, Ordering::Relaxed);
                drop(second);
            });
            drop(first);
            worker.join().unwrap();
        }
    }

    #[test]
    #[expect(unsafe_code)]
    fn panic_while_writing_frees_the_allocation() {
        let written = panic::catch_unwind(|| unsafe {
            ThinArc::<u64>::new_with((), Layout::new::<u64>(), |_| panic!("stop"))
        });
        assert!(written.is_err());
    }

    #[test]
    fn panic_while_dropping_frees_the_allocation() {
        struct Explodes;
        impl Drop for Explodes {
            fn drop(&mut self) {
                panic!("stop");
            }
        }

        let value = ThinArc::new(Explodes);
        assert!(panic::catch_unwind(AssertUnwindSafe(move || drop(value))).is_err());
    }
}

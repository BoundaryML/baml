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

/// A non-null pointer to a `T`, stored in 8 bytes on every target (see
/// [`AbiSlot`]), so that a struct holding one has the same layout on wasm32 as
/// on a 64-bit target. `Option<ThinPtr<T>>` is also 8 bytes.
#[repr(transparent)]
pub struct ThinPtr<T: ?Sized>(AbiSlot<NonNull<PhantomData<T>>>);
// Not derived, here and below: a derive would ask of `T` what it gives the
// pointer.
impl<T: ?Sized> Clone for ThinPtr<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Copy for ThinPtr<T> {}

/// An `Option<ThinPtr<T>>` that any thread replaces whole: what an arena
/// holds of something that is made after the arena is. Unlike a
/// [`ThinPtr`], it may be absent; all zeroes is `None`. Stored in 8 bytes on
/// every target via [`AbiAtomicPtr`].
#[repr(transparent)]
pub struct AtomicOptionThinPtr<T: ?Sized> {
    address: AbiAtomicPtr<()>,
    points_at: PhantomData<ThinPtr<T>>,
}

impl<T: ?Sized> AtomicOptionThinPtr<T> {
    /// Pointing at nothing.
    pub const fn none() -> Self {
        Self {
            address: AbiAtomicPtr::null(),
            points_at: PhantomData,
        }
    }

    /// What it points at now.
    pub fn load(&self) -> Option<ThinPtr<T>> {
        let address = self.address.load(Ordering::Acquire);
        NonNull::new(address).map(ThinPtr::from_nn)
    }

    /// Replaces `current` with `new`, or gives back what is there if it is
    /// not `current`.
    pub fn replace(
        &self,
        current: Option<ThinPtr<T>>,
        new: ThinPtr<T>,
    ) -> Result<(), Option<ThinPtr<T>>> {
        self.replace_option(current, Some(new))
    }

    /// Replaces `current` with `new` (which may be `None`), or gives back what
    /// is there if it is not `current`.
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
    /// Whether the two point at the same place.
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

// SAFETY: a `ThinPtr` is an address. Every way from it to what it points at
// is `unsafe` and states what the caller has to know, on whichever thread.
#[expect(unsafe_code)]
unsafe impl<T: ?Sized> Send for ThinPtr<T> {}
// SAFETY: as above.
#[expect(unsafe_code)]
unsafe impl<T: ?Sized> Sync for ThinPtr<T> {}

impl<T: ?Sized> ThinPtr<T> {
    const fn from_nn<U>(ptr: NonNull<U>) -> Self {
        Self(AbiSlot::new(ptr.cast()))
    }

    const fn nn(self) -> NonNull<PhantomData<T>> {
        self.0.get()
    }

    /// # Safety
    ///
    /// `addr` is where a `T` is.
    #[expect(unsafe_code)]
    pub const unsafe fn from_addr(addr: NonNull<()>) -> Self {
        Self::from_nn(addr)
    }

    /// Converts a raw address as passed across the C ABI (null for `None`).
    ///
    /// Runtime functions called from compiled code take nullable object
    /// pointers as plain `*const u8`: `Option<ThinPtr<T>>` is a pointer in a
    /// register on 64-bit targets but an 8-byte struct, passed in memory, under
    /// the wasm32 C ABI.
    ///
    /// # Safety
    /// A non-null `addr` must point to a live `T`.
    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn from_raw_addr(addr: *const u8) -> Option<Self> {
        NonNull::new(addr.cast_mut().cast::<()>()).map(|nn| unsafe { Self::from_addr(nn) })
    }

    /// # Safety
    ///
    /// What this points at is a `C`.
    #[expect(unsafe_code)]
    pub const unsafe fn cast<C: ?Sized>(self) -> ThinPtr<C> {
        ThinPtr::from_nn(self.nn())
    }

    /// # Safety
    ///
    /// For all of `'h`:
    ///
    /// - This points at a `T` that is allocated, completely built and not
    ///   moved. For a heap object that includes a header that names the
    ///   layout the object has.
    /// - Nothing writes the `T`, from Rust or from compiled code, on this
    ///   thread or another, except what of it is in a cell (an atomic, a
    ///   lock, a [`SharedValue`](crate::SharedValue)), which is written as
    ///   the cell allows. In particular nothing has a [`Mut`] to it.
    /// - If the length of its tail is read from another object (see
    ///   [`ObjectTail`](crate::ObjectTail)), both of the above hold for that
    ///   object too.
    #[expect(unsafe_code)]
    pub const unsafe fn as_ref<'h>(self) -> Ref<'h, T> {
        Ref(self.nn().cast())
    }

    /// # Safety
    ///
    /// For all of `'h`:
    ///
    /// - This points at a `T` that is allocated, completely built and not
    ///   moved. For a heap object that includes a header that names the
    ///   layout the object has.
    /// - Nothing else reads or writes the `T`: no [`Ref`] or `Mut` to it, no
    ///   reference that was got through one, no compiled code and no other
    ///   thread.
    /// - If the length of its tail is read from another object (see
    ///   [`ObjectTail`](crate::ObjectTail)), that object is allocated,
    ///   completely built, not moved and not written.
    #[expect(unsafe_code)]
    pub const unsafe fn as_mut<'h>(self) -> Mut<'h, T> {
        Mut(self.nn().cast())
    }

    /// The address of what this refers to.
    pub const fn addr(self) -> NonNull<()> {
        self.nn().cast()
    }
}

/// A thin reference.
///
/// `&T` for a DST is a fat pointer in rust. This excludes the metadata and only holds a thin pointer.
#[repr(transparent)]
pub struct Ref<'h, T: ?Sized>(NonNull<PhantomData<&'h T>>);
impl<T: ?Sized> Clone for Ref<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Copy for Ref<'_, T> {}

impl<'h, T: ?Sized> Ref<'h, T> {
    /// # Safety
    ///
    /// What this refers to is a `C`, of which everything [`ThinPtr::as_ref`]
    /// asks is true for all of `'h`.
    #[expect(unsafe_code)]
    pub const unsafe fn cast<C: ?Sized>(self) -> Ref<'h, C> {
        Ref(self.0.cast())
    }

    /// The address of what this refers to.
    pub const fn addr(self) -> NonNull<()> {
        self.0.cast()
    }
}

/// A thin exclusive reference: what `&mut T` is to `&T`, this is to a
/// [`Ref`]. It is neither `Copy` nor `Clone`, so there is one way to write
/// through it at a time.
///
/// It derefs to a sized layout to read it. It derefs mutably only to a
/// [`WritableLayout`]: the fields of any other layout are written through
/// what the layout offers for it, or not at all.
#[repr(transparent)]
pub struct Mut<'h, T: ?Sized>(NonNull<PhantomData<&'h mut T>>);

impl<T: ?Sized> Mut<'_, T> {
    /// The address of what this refers to.
    pub const fn addr(&self) -> NonNull<()> {
        self.0.cast()
    }

    /// Reads through this: nothing is written while the [`Ref`] is in use.
    pub const fn as_ref(&self) -> Ref<'_, T> {
        Ref(self.0.cast())
    }
}

/// A thread-safe reference-counting pointer that is one word wide for every
/// `T`, including an unsized one.
///
/// An `Arc<str>` is two words, because the length of the `str` travels with
/// the pointer. A `ThinArc<str>` keeps the length in the allocation and reads
/// it back when it is dereferenced.
///
/// The allocation holds the count (8 bytes), then the pointer metadata of `T`
/// (nothing if `T` is sized, a `usize` length for a slice or a `str`), then
/// the `T` at its alignment.
///
/// There are no weak references.
#[repr(transparent)]
pub struct ThinArc<T: Pointee + ?Sized>(ThinPtr<ThinArcInner<T>>);

/// The sized start of a [`ThinArcInner`]: what can be read through a thin
/// pointer before the metadata of `T` is known.
#[repr(C)]
struct ThinArcHeader<M> {
    strong: AtomicU64,
    // weak: AtomicU64,
    metadata: M,
}

/// Byte offset of the bytes of a `ThinArc<[u8]>` from the pointer
/// `into_raw` returns: `ThinArcInner<[u8]>` is `repr(C)` and a `u8` needs no
/// padding after the header.
pub const THIN_ARC_BYTES_DATA_OFFSET: usize = size_of::<ThinArcHeader<usize>>();

/// Byte offset of the strong count of a `ThinArc` from the pointer `into_raw`
/// returns.
pub const THIN_ARC_STRONG_OFFSET: usize = ::core::mem::offset_of!(ThinArcHeader<usize>, strong);

#[repr(C)]
struct ThinArcInner<T: Pointee + ?Sized> {
    header: ThinArcHeader<T::Metadata>,
    data: T,
}

/// Frees an allocation when dropped, so that a panic while the data is being
/// written or dropped does not leak the allocation.
struct Allocation {
    start: NonNull<u8>,
    layout: Layout,
}

impl Drop for Allocation {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: `start` was allocated with `layout`, and nothing uses it
        // after this.
        unsafe { alloc::dealloc(self.start.as_ptr(), self.layout) }
    }
}

impl<T> ThinArc<T> {
    /// Allocates `data` with a reference count of one.
    #[expect(unsafe_code)]
    pub fn new(data: T) -> Self {
        // SAFETY: the layout is that of a `T`, and the write initializes it.
        unsafe { Self::new_with((), Layout::new::<T>(), |uninit| uninit.write(data)) }
    }
}

impl ThinArc<[u8]> {
    /// `len` zeros. `None` if there is not enough memory.
    #[expect(unsafe_code)]
    pub fn try_zeroed(len: usize) -> Option<Self> {
        let layout = Layout::array::<u8>(len).ok()?;
        // SAFETY: the layout is that of `len` bytes, and all are written.
        unsafe { Self::try_new_with(len, layout, |bytes| bytes.cast::<u8>().write_bytes(0, len)) }
            .ok()
    }
}

impl<T: Pointee + ?Sized> ThinArc<T> {
    /// The count past which [`Clone::clone`] aborts the process.
    const MAX_STRONG: u64 = u64::MAX / 2;

    /// Allocates a `T` whose pointer metadata is `metadata`, with a reference
    /// count of one, and calls `init` to write the `T` in place.
    ///
    /// This is how to make an unsized `T` that cannot be built by value, such
    /// as a struct that ends in a `str`.
    ///
    /// # Safety
    ///
    /// - `layout` is the layout of a `T` whose pointer metadata is `metadata`.
    /// - `init` initializes all of the `T` it is given a pointer to.
    #[expect(unsafe_code)]
    pub unsafe fn new_with(
        metadata: T::Metadata,
        layout: Layout,
        init: impl FnOnce(*mut T),
    ) -> Self {
        // SAFETY: the caller keeps the same contract.
        unsafe { Self::try_new_with(metadata, layout, init) }
            .unwrap_or_else(|layout| alloc::handle_alloc_error(layout))
    }

    /// [`new_with`](Self::new_with) that returns the layout if there is not
    /// enough memory for it.
    ///
    /// # Safety
    ///
    /// As for [`new_with`](Self::new_with).
    #[expect(unsafe_code)]
    pub(crate) unsafe fn try_new_with(
        metadata: T::Metadata,
        layout: Layout,
        init: impl FnOnce(*mut T),
    ) -> Result<Self, Layout> {
        let Ok((inner_layout, _)) = Layout::new::<ThinArcHeader<T::Metadata>>().extend(layout)
        else {
            return Err(layout);
        };
        // What `repr(C)` gives a `ThinArcInner<T>`: the header, the data at
        // its alignment, then padding up to the alignment of the whole.
        let inner_layout = inner_layout.pad_to_align();
        // SAFETY: the layout includes the count, so its size is not zero.
        let Some(start) = NonNull::new(unsafe { alloc::alloc(inner_layout) }) else {
            return Err(inner_layout);
        };
        let allocation = Allocation {
            start,
            layout: inner_layout,
        };
        let inner = Self::widen(start.cast(), metadata);
        // SAFETY: by the caller's contract `inner` covers exactly the
        // allocation, so both fields are inside it, and `init` initializes
        // the data before a reference to the whole is made.
        unsafe {
            (&raw mut (*inner).header).write(ThinArcHeader {
                strong: AtomicU64::new(1),
                metadata,
            });
            init(&raw mut (*inner).data);
            debug_assert_eq!(Layout::for_value(&*inner), inner_layout);
        }
        // The data is written, so from here the count owns the allocation.
        mem::forget(allocation);
        Ok(Self(ThinPtr::from_nn(start)))
    }

    /// Allocates a bitwise copy of `value` with a reference count of one.
    ///
    /// # Safety
    ///
    /// A bitwise copy of `value` is a second valid `T`.
    #[expect(unsafe_code)]
    unsafe fn copy_of(value: &T) -> Self {
        let source = ptr::from_ref(value);
        // SAFETY: the metadata and the layout are those of `value`, and the
        // copy initializes every byte of the new `T`.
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

    /// A pointer to the whole allocation that starts at `start`, which is
    /// wide if `T` is unsized.
    fn widen(
        start: NonNull<ThinArcHeader<T::Metadata>>,
        metadata: T::Metadata,
    ) -> *mut ThinArcInner<T> {
        // A pointer to a struct that ends in a `T` has the metadata of a
        // pointer to a `T`, and the cast keeps it.
        ptr_meta::from_raw_parts_mut::<T>(start.as_ptr().cast(), metadata) as *mut ThinArcInner<T>
    }

    fn header(&self) -> NonNull<ThinArcHeader<T::Metadata>> {
        // The header is the first field of a `repr(C)` struct, so it is where
        // the allocation starts.
        self.0.nn().cast()
    }

    /// How many references there are, for a test to see one released.
    #[cfg(test)]
    pub(crate) fn strong_count(&self) -> u64 {
        self.strong().load(Ordering::Relaxed)
    }

    #[expect(unsafe_code)]
    fn strong(&self) -> &AtomicU64 {
        // SAFETY: the allocation is live for as long as `self` is.
        unsafe { &(*self.header().as_ptr()).strong }
    }

    #[expect(unsafe_code)]
    fn inner(&self) -> *mut ThinArcInner<T> {
        let header = self.header();
        // SAFETY: the allocation is live for as long as `self` is, and the
        // metadata is not written again once the allocation is made.
        let metadata = unsafe { (&raw const (*header.as_ptr()).metadata).read() };
        Self::widen(header, metadata)
    }

    /// Returns `true` if there are no other `ThinArc` references to the same allocation.
    #[inline]
    pub fn is_unique(&self) -> bool {
        self.strong().load(Ordering::Acquire) == 1
    }

    /// Consumes this `ThinArc`, returning its non-null raw allocation pointer
    /// without decrementing the strong reference count.
    ///
    /// To avoid a memory leak, the pointer must eventually be passed back to
    /// [`Self::from_raw`].
    #[inline]
    pub fn into_raw(this: Self) -> NonNull<core::ffi::c_void> {
        let ptr = this.0.nn().cast::<core::ffi::c_void>();
        mem::forget(this);
        ptr
    }

    /// Reconstructs a `ThinArc<T>` from a raw pointer previously returned by
    /// [`Self::into_raw`].
    ///
    /// # Safety
    ///
    /// `ptr` must have been produced by [`Self::into_raw`] for the exact same
    /// type `T`, and ownership of one strong reference must be transferred to
    /// the returned `ThinArc<T>`.
    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn from_raw(ptr: NonNull<core::ffi::c_void>) -> Self {
        Self(ThinPtr::from_nn(ptr))
    }

    /// Increments the strong reference count of the `ThinArc<T>` at `ptr` and
    /// returns a new owned `ThinArc<T>` without consuming the caller's reference.
    ///
    /// # Safety
    ///
    /// `ptr` must have been produced by [`Self::into_raw`] for the exact same
    /// type `T` and must remain live (strong count >= 1) for the entire duration
    /// of this call.
    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn clone_from_raw(ptr: NonNull<core::ffi::c_void>) -> Self {
        let header: NonNull<ThinArcHeader<T::Metadata>> = ptr.cast();
        // SAFETY: caller guarantees `ptr` points to a live `ThinArcInner<T>`.
        let strong = unsafe { &(*header.as_ptr()).strong };
        if strong.fetch_add(1, Ordering::Relaxed) > Self::MAX_STRONG {
            std::process::abort();
        }
        Self(ThinPtr::from_nn(ptr))
    }

    /// Returns `true` if the `ThinArc<T>` at `ptr` currently has strong count 1.
    ///
    /// # Safety
    ///
    /// `ptr` must have been produced by [`Self::into_raw`] for the exact same
    /// type `T` and must remain live for the duration of this call.
    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn is_unique_raw(ptr: NonNull<core::ffi::c_void>) -> bool {
        let header: NonNull<ThinArcHeader<T::Metadata>> = ptr.cast();
        // SAFETY: caller guarantees `ptr` points to a live `ThinArcInner<T>`.
        unsafe { (*header.as_ptr()).strong.load(Ordering::Acquire) == 1 }
    }

    /// Returns a raw pointer to the inner `T` data given a raw pointer from
    /// [`Self::into_raw`].
    ///
    /// # Safety
    ///
    /// `ptr` must have been produced by [`Self::into_raw`] for the exact same
    /// type `T` and must remain live for as long as the returned pointer is used.
    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn data_ptr_from_raw(ptr: NonNull<core::ffi::c_void>) -> *mut T {
        let header: NonNull<ThinArcHeader<T::Metadata>> = ptr.cast();
        // SAFETY: caller guarantees `ptr` points to a live `ThinArcInner<T>`,
        // and `metadata` is immutable after construction.
        let metadata = unsafe { (&raw const (*header.as_ptr()).metadata).read() };
        let inner = Self::widen(header, metadata);
        // SAFETY: `inner` covers the live allocation.
        unsafe { &raw mut (*inner).data }
    }

    /// Returns a mutable reference to the inner `T` if there are no other
    /// `ThinArc` references to the same allocation.
    #[expect(unsafe_code)]
    pub fn get_mut(this: &mut Self) -> Option<&mut T> {
        if this.is_unique() {
            // SAFETY: strong count is 1 (and there are no weak refs) and we
            // hold `&mut Self`, so this is the sole reference to the data.
            Some(unsafe { &mut (*this.inner()).data })
        } else {
            None
        }
    }
}

impl From<&str> for ThinArc<str> {
    #[expect(unsafe_code)]
    fn from(text: &str) -> Self {
        // SAFETY: a copy of the bytes of a `str` is a `str`.
        unsafe { Self::copy_of(text) }
    }
}

impl<T: Copy> From<&[T]> for ThinArc<[T]> {
    #[expect(unsafe_code)]
    fn from(slice: &[T]) -> Self {
        // SAFETY: the elements are `Copy`.
        unsafe { Self::copy_of(slice) }
    }
}

impl<T: Pointee + ?Sized> Deref for ThinArc<T> {
    type Target = T;

    #[expect(unsafe_code)]
    fn deref(&self) -> &T {
        // SAFETY: the data is initialized, and it is not dropped or freed
        // while a `ThinArc` to it is left.
        unsafe { &(*self.inner()).data }
    }
}

impl<T: Pointee + ?Sized> Clone for ThinArc<T> {
    fn clone(&self) -> Self {
        // `Relaxed` is enough: a new reference is only ever made from one
        // that already exists, and that one keeps the count above zero
        // however this is ordered against other threads.
        if self.strong().fetch_add(1, Ordering::Relaxed) > Self::MAX_STRONG {
            // Only leaked clones get the count this far. It must not wrap
            // around to zero while there are references.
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
        // This was the last reference. The `Acquire` pairs with the `Release`
        // of every other decrement, so whatever another thread did to the
        // data through its reference is visible here before the data is
        // dropped.
        atomic::fence(Ordering::Acquire);
        let inner = self.inner();
        // SAFETY: no other reference is left, so the allocation is this
        // thread's to read, drop and free.
        unsafe {
            let _allocation = Allocation {
                start: self.0.nn().cast(),
                layout: Layout::for_value(&*inner),
            };
            ptr::drop_in_place(&raw mut (*inner).data);
        }
    }
}

// SAFETY: a `ThinArc<T>` gives every thread that has one a `&T`, and whichever
// thread drops the last one drops the `T`, as with `Arc<T>`.
#[expect(unsafe_code)]
unsafe impl<T: Pointee + Send + Sync + ?Sized> Send for ThinArc<T> {}
// SAFETY: as above.
#[expect(unsafe_code)]
unsafe impl<T: Pointee + Send + Sync + ?Sized> Sync for ThinArc<T> {}

/// A sized layout whose fields can be assigned through a [`Mut`].
///
/// # Safety
///
/// No field of the layout that code outside this crate can assign is read by
/// a safe function of this crate to decide what memory to touch: not a layout
/// tag, and not a count that the length of a tail is worked out from, in this
/// object or in another.
#[expect(unsafe_code)]
pub unsafe trait WritableLayout {}

// Only a sized `T` is dereferenced: a reference to an unsized one needs the
// length of its tail, which a thin pointer does not have. The fields of an
// unsized layout are read through the accessors that
// `#[derive(ThinAccess)]` makes.

impl<T> Deref for Mut<'_, T> {
    type Target = T;

    #[expect(unsafe_code)]
    fn deref(&self) -> &T {
        // SAFETY: whoever made this said that the object is completely built
        // and gave it the object to itself.
        unsafe { self.0.cast().as_ref() }
    }
}

impl<T: WritableLayout> DerefMut for Mut<'_, T> {
    #[expect(unsafe_code)]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as above, and this is borrowed for as long as the
        // reference is, so there is no second one.
        unsafe { self.0.cast().as_mut() }
    }
}

impl<'h, T> Deref for Ref<'h, T> {
    type Target = T;

    #[expect(unsafe_code)]
    fn deref(&self) -> &'h T {
        // SAFETY: whoever made this said that for all of `'h` the object is
        // completely built and nothing writes it but what of it is in a
        // cell.
        unsafe { self.0.cast().as_ref() }
    }
}

// Rust tests: reference counts and allocations cannot be observed from BAML.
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

    /// Adds one to its counter each time a value is dropped.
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
        // SAFETY: `raw` is a live `ThinArc<[u8]>`, released below.
        let data = unsafe { ThinArc::<[u8]>::data_ptr_from_raw(raw) };
        assert_eq!(
            data.cast::<u8>() as usize - raw.as_ptr() as usize,
            super::THIN_ARC_BYTES_DATA_OFFSET
        );
        // SAFETY: `raw` came from `into_raw` and is reclaimed once.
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
        // SAFETY: the layout is that of three elements, and all three are
        // written.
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
        // SAFETY: the layout is that of a `Text` of `source.len()` bytes, and
        // both fields are written.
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

    // The three tests below pass without the fix they cover; what fails
    // without it is Miri: its data race check for the first, its leak check
    // for the other two.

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
        // SAFETY: the layout is that of a `u64`, and `init` does not return.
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

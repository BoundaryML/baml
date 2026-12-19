mod array;
mod bigint;
mod cell;
mod class;
mod enums;
mod function;
mod future;
mod instance;
mod interface;
mod map;
mod package;
mod string;
mod tuple;
mod type_alias;
mod types;
mod uint8array;

use std::sync::atomic::{AtomicU8, Ordering};

pub use array::*;
pub use bex2_heap_types_macros::ThinAccess;
pub use bigint::*;
use bitflags::bitflags;
pub use cell::*;
pub use class::*;
pub use enums::*;
pub use function::*;
pub use future::*;
pub use instance::*;
pub use interface::*;
pub use map::*;
pub use package::*;
use ptr_meta::Pointee;
pub use string::*;
pub use tuple::*;
pub use type_alias::*;
pub use types::*;
pub use uint8array::*;

use crate::ThinPtr;

#[derive(Pointee)]
#[repr(C, align(16))]
pub struct Object {
    // Not public, here and in every layout: `entomb` runs the destructor of
    // the layout the header names, so nothing outside this crate may change
    // it.
    pub(crate) header: ObjectHeader,
    _data: [u8],
}

#[repr(C)]
pub struct ObjectHeader {
    pub layout: ObjectLayout,
    pub flags: AtomicObjectHeaderFlags,
}
const _: () = assert!(::core::mem::size_of::<ObjectHeader>() == 2);
const _: () = assert!(::core::mem::align_of::<ObjectHeader>() == 1);
const _: () = assert!(::core::mem::offset_of!(ObjectHeader, layout) == 0);
const _: () = assert!(::core::mem::offset_of!(ObjectHeader, flags) == 1);

impl ObjectHeader {
    pub const fn new(layout: ObjectLayout) -> Self {
        Self {
            layout,
            flags: AtomicObjectHeaderFlags::new(ObjectHeaderFlags::empty()),
        }
    }

    pub const fn with_flags(layout: ObjectLayout, flags: ObjectHeaderFlags) -> Self {
        Self {
            layout,
            flags: AtomicObjectHeaderFlags::new(flags),
        }
    }

    pub fn flags(&self) -> ObjectHeaderFlags {
        self.flags.load(Ordering::Relaxed)
    }

    pub fn try_lock(&self) -> bool {
        !self
            .flags
            .fetch_or(ObjectHeaderFlags::LOCKED, Ordering::Acquire)
            .contains(ObjectHeaderFlags::LOCKED)
    }

    pub fn lock(&self) {
        while !self.try_lock() {
            ::core::hint::spin_loop();
        }
    }

    pub fn unlock(&self) {
        self.flags
            .fetch_and(ObjectHeaderFlags::LOCKED.complement(), Ordering::Release);
    }

    /// Atomically sets [`ObjectHeaderFlags::CLEANED_UP`] and returns `true` iff
    /// this call transitioned the flag from unset to set (run-once finalizer latch).
    #[inline]
    pub fn begin_cleanup(&self) -> bool {
        !self
            .flags
            .fetch_or(ObjectHeaderFlags::CLEANED_UP, Ordering::AcqRel)
            .contains(ObjectHeaderFlags::CLEANED_UP)
    }
}

/// Writes an [`ObjectHeader`] with empty flags at `ptr`.
///
/// # Safety
///
/// `ptr` must point to the start of a writable allocation that is being
/// initialized as an object of layout `layout`, with exclusive access.
#[inline]
#[expect(unsafe_code)]
pub const unsafe fn write_header(ptr: *mut u8, layout: ObjectLayout) {
    // SAFETY: caller's contract, and `align_of::<ObjectHeader>() == 1`.
    unsafe { ptr.cast::<ObjectHeader>().write(ObjectHeader::new(layout)) }
}

/// Attempts to acquire the per-object spinlock in byte 1 ([`ObjectHeaderFlags::LOCKED`]).
///
/// Returns `true` if the lock was acquired, `false` if already held.
///
/// # Safety
///
/// `obj` must point to a live heap object in writable memory.
#[inline]
#[expect(unsafe_code)]
pub unsafe fn try_lock_object(obj: *mut u8) -> bool {
    // SAFETY: every object starts with `ObjectHeader`, whose `flags` field is `AtomicU8`.
    unsafe { (&*obj.cast::<ObjectHeader>()).try_lock() }
}

/// Acquires the per-object spinlock in byte 1 ([`ObjectHeaderFlags::LOCKED`]),
/// spinning until it becomes available.
///
/// # Safety
///
/// As for [`try_lock_object`].
#[inline]
#[expect(unsafe_code)]
pub unsafe fn lock_object(obj: *mut u8) {
    // SAFETY: caller's contract.
    unsafe { (&*obj.cast::<ObjectHeader>()).lock() }
}

/// Releases the per-object spinlock in byte 1 ([`ObjectHeaderFlags::LOCKED`]).
///
/// # Safety
///
/// The calling thread must currently hold the lock on `obj`.
#[inline]
#[expect(unsafe_code)]
pub unsafe fn unlock_object(obj: *mut u8) {
    // SAFETY: every object starts with `ObjectHeader`, whose `flags` field is `AtomicU8`.
    unsafe { (&*obj.cast::<ObjectHeader>()).unlock() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ObjectLayout {
    Tombstone = 0,
    Instance,
    RustInstance,
    Array,
    ArrayStorage,
    Map,
    MapEntries,
    MapIndex,
    String,
    SmallString,
    StringSlice,
    Type,
    RawFunction,
    RealizedFunction,
    Closure,
    BoundMethod,
    HostClosure,
    Cell,
    Future,
    BigInt,
    Bytes,
    Tuple,
    EnumVariant,
    Class,
    Enum,
    Interface,
    ImplRule,
    ImplRuleTable,
    Package,
    TypeAlias,
}

bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ObjectHeaderFlags: u8 {
        const SLICE_MARK = 1 << 0;
        const CLEANED_UP = 1 << 1;
        /// A parallel collection is moving this object (see
        /// [`ThinPtr::<Object>::claim_forwarding`]). Only set during a collection.
        const FORWARDING = 1 << 2;
        const LOCKED = 1 << 7;
    }
}

/// Atomic wrapper around [`ObjectHeaderFlags`] (same 1-byte layout as `u8`).
///
/// Relaxed loads/stores compile to a plain byte load/store; `LOCKED` (bit 7)
/// can be acquired/released concurrently without aliasing UB against readers
/// of other flags (such as `SLICE_MARK` during STW GC).
#[repr(transparent)]
pub struct AtomicObjectHeaderFlags(AtomicU8);
const _: () = assert!(::core::mem::size_of::<AtomicObjectHeaderFlags>() == 1);

impl AtomicObjectHeaderFlags {
    pub const fn new(flags: ObjectHeaderFlags) -> Self {
        Self(AtomicU8::new(flags.bits()))
    }

    #[inline]
    pub fn load(&self, ordering: Ordering) -> ObjectHeaderFlags {
        ObjectHeaderFlags::from_bits_retain(self.0.load(ordering))
    }

    #[inline]
    pub fn store(&self, flags: ObjectHeaderFlags, ordering: Ordering) {
        self.0.store(flags.bits(), ordering);
    }

    #[inline]
    pub fn fetch_or(&self, flags: ObjectHeaderFlags, ordering: Ordering) -> ObjectHeaderFlags {
        ObjectHeaderFlags::from_bits_retain(self.0.fetch_or(flags.bits(), ordering))
    }

    #[inline]
    pub fn fetch_and(&self, flags: ObjectHeaderFlags, ordering: Ordering) -> ObjectHeaderFlags {
        ObjectHeaderFlags::from_bits_retain(self.0.fetch_and(flags.bits(), ordering))
    }
}

impl<'h> crate::Ref<'h, Object> {
    #[inline]
    #[expect(unsafe_code)]
    pub const fn header(self) -> &'h ObjectHeader {
        let addr: ::core::ptr::NonNull<ObjectHeader> = self.addr().cast();
        // SAFETY: every live object starts with an initialized `ObjectHeader`
        // whose `layout` is immutable while `self` is live and whose `flags`
        // is atomic.
        unsafe { addr.as_ref() }
    }

    #[inline]
    pub const fn layout(self) -> ObjectLayout {
        self.header().layout
    }

    #[inline]
    pub fn flags(self) -> ObjectHeaderFlags {
        self.header().flags()
    }
}
impl crate::Mut<'_, Object> {
    #[inline]
    #[expect(unsafe_code)]
    pub const fn header(&self) -> &ObjectHeader {
        let addr: ::core::ptr::NonNull<ObjectHeader> = self.addr().cast();
        // SAFETY: as for `Ref::header`.
        unsafe { addr.as_ref() }
    }

    #[inline]
    pub const fn layout(&self) -> ObjectLayout {
        self.header().layout
    }

    pub fn flags(&self) -> ObjectHeaderFlags {
        self.header().flags()
    }
}

/// Represents an object which is no longer present here.
/// It has either been dropped or has been moved by GC.
#[repr(C, align(16))]
pub struct TombstoneObject {
    pub(crate) header: ObjectHeader,
    // A field and not padding, so that writing a tombstone initializes all
    // sixteen bytes: the bytes of padding would be left uninitialized.
    reserved: [u8; 6],
    /// If `None` then the object has been dropped and no references to it should still exist.
    /// Is only `Some` during GC
    pub forward: Option<ThinPtr<Object>>,
}
// Every layout is aligned to 16 bytes, so each is at least that long: there
// is room for a tombstone wherever there is an object.
const _: () = assert!(::core::mem::size_of::<TombstoneObject>() == 16);
const _: () = assert!(::core::mem::offset_of!(TombstoneObject, forward) == 8);

impl TombstoneObject {
    const fn new(forward: Option<ThinPtr<Object>>) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Tombstone),
            reserved: [0; 6],
            forward,
        }
    }
}

/// Writes a freed tombstone over an object when dropped.
struct Entomb(::core::ptr::NonNull<TombstoneObject>);

impl Drop for Entomb {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: whoever made this has the object to itself, and every
        // layout is aligned as a tombstone is and is no shorter than one.
        unsafe { self.0.write(TombstoneObject::new(None)) }
    }
}

impl crate::Mut<'_, Object> {
    /// Replaces this object with a [`TombstoneObject`] that says where the
    /// object now is. Nothing the object owns is released: its copy owns it.
    ///
    /// This and not [`entomb`](Self::entomb) is what is done to the old
    /// place of an object that has been moved.
    ///
    /// # Safety
    ///
    /// The whole object has been copied, byte for byte, to `to`.
    #[expect(unsafe_code)]
    pub unsafe fn forward(self, to: ThinPtr<Object>) {
        let start: ::core::ptr::NonNull<TombstoneObject> = self.addr().cast();
        // SAFETY: this has the object to itself, and every layout is aligned
        // as a tombstone is and is no shorter than one.
        unsafe { start.write(TombstoneObject::new(Some(to))) }
    }
}

impl ThinPtr<Object> {
    /// For a collection that moves objects on several threads: claims the
    /// right to move this object. `Ok` means this thread must copy it and then
    /// call [`publish_forwarding`](Self::publish_forwarding); `Err` gives
    /// where another thread moved it (waiting until that move is published).
    ///
    /// The layout stays as it is until the move is published, so the winner
    /// can still read the object's size.
    ///
    /// # Safety
    ///
    /// This points at an object or a tombstone with a forward address, and
    /// during the collection every thread that moves objects goes through this
    /// method and reads the header only atomically.
    #[expect(unsafe_code)]
    #[inline]
    pub unsafe fn claim_forwarding(self) -> Result<(), Self> {
        let base = self.addr().as_ptr().cast::<u8>();
        // SAFETY: the header is the object's first two bytes (layout, flags),
        // and while objects move it is only read and written atomically.
        let (layout, flags) =
            unsafe { (AtomicU8::from_ptr(base), AtomicU8::from_ptr(base.add(1))) };
        let tombstone = ObjectLayout::Tombstone as u8;
        if layout.load(Ordering::Acquire) != tombstone {
            // Relaxed: the claim needs atomicity (one winner), not ordering.
            // What the winner copies was written before the collection, which
            // every mover already sees; a loser orders itself on the tombstone
            // below, which the winner releases after copying.
            let prev = flags.fetch_or(ObjectHeaderFlags::FORWARDING.bits(), Ordering::Relaxed);
            if prev & ObjectHeaderFlags::FORWARDING.bits() == 0 {
                return Ok(());
            }
            while layout.load(Ordering::Acquire) != tombstone {
                ::core::hint::spin_loop();
            }
        }
        // SAFETY: a published tombstone has its forward address at offset 8,
        // written before the layout byte was released.
        let forward = unsafe { base.add(8).cast::<Option<Self>>().read() };
        Err(forward.expect("a moved object has a forward address"))
    }

    /// Finishes a move claimed with [`claim_forwarding`](Self::claim_forwarding):
    /// clears the claim in the copy and turns this place into a tombstone that
    /// says where the object is now.
    ///
    /// # Safety
    ///
    /// This thread claimed the object, and copied all of it, byte for byte, to
    /// `to`, which no other thread can see yet.
    #[expect(unsafe_code)]
    #[inline]
    pub unsafe fn publish_forwarding(self, to: Self) {
        let base = self.addr().as_ptr().cast::<u8>();
        // SAFETY: the copy is private to this thread until published, so a
        // load and a store need no read-modify-write.
        let flags = &unsafe { to.as_ref() }.header().flags;
        flags.store(
            flags.load(Ordering::Relaxed) - ObjectHeaderFlags::FORWARDING,
            Ordering::Relaxed,
        );
        // SAFETY: bytes 8..16 of the old place are read by nobody until the
        // layout byte is released below; the layout byte is read atomically.
        unsafe {
            base.add(8).cast::<Option<Self>>().write(Some(to));
            AtomicU8::from_ptr(base).store(ObjectLayout::Tombstone as u8, Ordering::Release);
        }
    }
}

/// How long the unsized tail of a layout is.
///
/// A pointer to an object is thin, so only the object says how many elements
/// follow its fields: in one of those fields, or for a callable in its
/// function.
///
/// # Safety
///
/// `tail_len` returns the number of elements in the tail of the object, and
/// `bytes_after_tail` the number of bytes after the tail that are the
/// object's.
#[expect(unsafe_code)]
pub unsafe trait ObjectTail {
    /// `prefix` is the object with none of its tail: every other field of it
    /// can be read.
    ///
    /// # Safety
    ///
    /// If the length is read from another object, that object is allocated,
    /// completely built and where it was when this one was made, and nothing
    /// is writing it.
    unsafe fn tail_len(prefix: &Self) -> u64;

    /// How many bytes of the object follow its tail: what the layout has no
    /// field for.
    ///
    /// # Safety
    ///
    /// As for [`Self::tail_len`].
    unsafe fn bytes_after_tail(_prefix: &Self) -> u64 {
        0
    }
}

// SAFETY: a sized layout has no tail.
#[expect(unsafe_code)]
unsafe impl<T> ObjectTail for T {
    unsafe fn tail_len(_prefix: &Self) -> u64 {
        0
    }
}

/// Where a `T` lands when it follows one byte, which is the alignment of `T`.
/// `align_of` cannot be asked, because most layouts are unsized.
#[repr(C)]
struct AlignProbe<T: ?Sized> {
    _byte: u8,
    object: T,
}

/// Room for an [`AlignProbe`] to point into.
#[repr(C, align(64))]
struct AlignScratch([u8; 128]);

/// The alignment of `T`.
///
/// # Safety
///
/// `probe` points at an [`AlignScratch`], and `T` is aligned to no more than
/// the size of one.
#[expect(unsafe_code)]
const unsafe fn align_of_pointee<T: ?Sized>(probe: *const AlignProbe<T>) -> usize {
    // SAFETY: only the address of the field is taken, and by the caller's
    // contract it is inside the scratch.
    unsafe {
        (&raw const (*probe).object)
            .cast::<u8>()
            .offset_from_unsigned(probe.cast::<u8>())
    }
}

/// The alignment of a layout, sized or not.
macro_rules! align_of_object {
    ($object:ty) => {
        // A constant, so that a layout aligned past the scratch stops the
        // build where it would otherwise be read out of bounds.
        const {
            let scratch = AlignScratch([0; 128]);
            #[allow(
                clippy::ptr_as_ptr,
                reason = "`cast` takes only sized types, and most layouts are not"
            )]
            let probe = ::core::ptr::slice_from_raw_parts(&raw const scratch, 0)
                as *const AlignProbe<$object>;
            // SAFETY: the probe points at the scratch.
            unsafe { align_of_pointee(probe) }
        }
    };
}

/// Asserts, for every layout an [`ObjectHeader`] can name, what lets an
/// [`Object`] be read as the struct of that layout: the struct is aligned as
/// an `Object` is and has a correctly positioned header.
///
/// The struct of a layout is named after it (`Bytes` is laid out by
/// `BytesObject`), so a layout cannot be listed with the struct of another.
macro_rules! object_layouts {
    ($($variant:ident),+ $(,)?) => {
        ::paste::paste! {
            object_layouts!(@ $($variant => [<$variant Object>]),+);
        }
    };
    (@ $($variant:ident => $object:ty),+) => {
        // Every layout is listed: there is no catch-all arm.
        const _: fn(&ObjectLayout) = |layout| match layout {
            $(ObjectLayout::$variant => {})+
        };
        $(
            #[expect(unsafe_code)]
            const _: () = assert!(align_of_object!($object) == align_of_object!(Object));
            const _: () = assert!(::core::mem::offset_of!($object, header) == 0);
            const _: fn(&$object) -> &ObjectHeader = |object| &object.header;

            impl<'h> crate::Ref<'h, $object> {
                #[expect(unsafe_code)]
                pub const fn header(self) -> &'h ObjectHeader {
                    let addr: ::core::ptr::NonNull<ObjectHeader> = self.addr().cast();
                    unsafe { addr.as_ref() }
                }
            }
            impl crate::Mut<'_, $object> {
                #[expect(unsafe_code)]
                pub const fn header(&self) -> &ObjectHeader {
                    let addr: ::core::ptr::NonNull<ObjectHeader> = self.addr().cast();
                    unsafe { addr.as_ref() }
                }
            }
        )+
        impl crate::Ref<'_, Object> {
            /// How many bytes the object takes up: its fields, its tail, what
            /// follows its tail, and padding up to its alignment.
            #[expect(unsafe_code)]
            #[expect(
                clippy::ptr_as_ptr,
                reason = "`cast` takes only sized types, and most layouts are not"
            )]
            pub fn size_in_bytes(self) -> usize {
                let start = self.addr().cast::<TombstoneObject>().as_ptr().cast_const();
                let (size, after) = match self.header().layout {
                    $(
                        ObjectLayout::$variant => {
                            // A cast from a slice keeps its length and not
                            // the type of its elements.
                            let prefix =
                                ::core::ptr::slice_from_raw_parts(start, 0) as *const $object;
                            // SAFETY: this refers to an object of the layout
                            // its header names, and whatever says how long
                            // its tail is can be read.
                            let (len, after) = unsafe {
                                (
                                    <$object as ObjectTail>::tail_len(&*prefix),
                                    <$object as ObjectTail>::bytes_after_tail(&*prefix),
                                )
                            };
                            let len = usize::try_from(len).unwrap_or_else(|_| {
                                unreachable!("the tail of an object is in memory")
                            });
                            let object =
                                ::core::ptr::slice_from_raw_parts(start, len) as *const $object;
                            // SAFETY: the pointer is to the whole object.
                            (unsafe { ::core::mem::size_of_val(&*object) }, after)
                        }
                    )+
                };
                usize::try_from(after)
                    .ok()
                    .and_then(|after| size.checked_add(after))
                    .and_then(|size| size.checked_next_multiple_of(::core::mem::align_of::<TombstoneObject>()))
                    .unwrap_or_else(|| unreachable!("an object is in memory"))
            }
        }

        impl crate::Mut<'_, Object> {
            /// Releases what this object owns and replaces it with a freed [`TombstoneObject`].
            ///
            /// What it owns is what its fields and its tail hold. What a list
            /// in a [`PackageArena`](crate::PackageArena) holds is the
            /// arena's to release.
            ///
            /// # Safety
            ///
            /// - The object has not been copied to another place: one that has is [forwarded](Self::forward), because its copy owns what it owned.
            /// - If the object is in a [`PackageArena`](crate::PackageArena), this is the arena releasing it.
            /// - If the object owns something and the length of its tail is read from another object, what [`ObjectTail::tail_len`] asks of that object is true.
            #[expect(unsafe_code)]
            #[expect(
                clippy::ptr_as_ptr,
                reason = "`cast` takes only sized types, and most layouts are not"
            )]
            pub unsafe fn entomb(self) {
                let layout = self.layout();
                let start: ::core::ptr::NonNull<TombstoneObject> = self.addr().cast();
                // Dropped once the destructors have run, and also if one of
                // them panics: an object left as it was would be released a
                // second time.
                let _tombstone = Entomb(start);
                match layout {
                    $(
                        ObjectLayout::$variant => {
                            // A layout that owns nothing has no destructor to
                            // run, so its length is not worked out: that of a
                            // callable is read from its function, which may
                            // be gone by now.
                            if const { ::core::mem::needs_drop::<$object>() } {
                                // A cast from a slice keeps its length and
                                // not the type of its elements.
                                let start = start.as_ptr();
                                let prefix =
                                    ::core::ptr::slice_from_raw_parts_mut(start, 0) as *mut $object;
                                // SAFETY: the fields before the tail are those
                                // of a live object, and by the caller's
                                // contract whatever says its length is
                                // allocated.
                                let len = unsafe { <$object as ObjectTail>::tail_len(&*prefix) };
                                let len = usize::try_from(len).unwrap_or_else(|_| {
                                    unreachable!("the tail of an object is in memory")
                                });
                                let object =
                                    ::core::ptr::slice_from_raw_parts_mut(start, len) as *mut $object;
                                // SAFETY: the pointer is to the whole object,
                                // which nothing else is using and which is a
                                // tombstone from here on.
                                unsafe { ::core::ptr::drop_in_place(object) };
                            }
                        }
                    )+
                }
            }
        }
    };
}

object_layouts! {
    Tombstone,
    Instance,
    RustInstance,
    Array,
    ArrayStorage,
    Map,
    MapEntries,
    MapIndex,
    String,
    SmallString,
    StringSlice,
    Type,
    RawFunction,
    RealizedFunction,
    Closure,
    BoundMethod,
    HostClosure,
    Cell,
    Future,
    BigInt,
    Bytes,
    Tuple,
    EnumVariant,
    Class,
    Enum,
    Interface,
    ImplRule,
    ImplRuleTable,
    Package,
    TypeAlias,
}

// Rust tests: what an object releases, how long it says it is, and what is
// left where it was, cannot be observed from BAML. That a resource is
// released exactly once is checked by running them under Miri, which fails
// on a leak and on a second release; the tests also count references, so
// that one never released fails without Miri too.
#[cfg(test)]
mod tests {
    use std::{
        alloc::{Layout, alloc_zeroed, dealloc},
        mem,
        num::NonZeroU32,
        ptr::{self, NonNull},
    };

    use baml_type::TyTemplate;

    use super::*;
    use crate::{ArenaList, AtomicOptionThinPtr, SharedValue, ThinArc, TypeHead, Value};

    /// Zeroed memory to build an object in, freed when dropped.
    struct Room {
        start: NonNull<u8>,
        layout: Layout,
    }

    impl Room {
        /// Room for any object of these tests.
        fn new() -> Self {
            Self::of(512)
        }

        /// Exactly `size` bytes, so that Miri sees a read past an object.
        #[expect(unsafe_code)]
        fn of(size: usize) -> Self {
            let layout = Layout::from_size_align(size, 16).unwrap();
            // SAFETY: no object is of no bytes.
            let start = NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
            Self { start, layout }
        }

        /// Where the object goes. A pointer to a wide layout is made by a
        /// cast from a slice at this address, which keeps the length of the
        /// slice and not the type of its elements.
        fn start(&self) -> *mut TombstoneObject {
            self.start.cast::<TombstoneObject>().as_ptr()
        }

        #[expect(unsafe_code)]
        fn object(&self) -> ThinPtr<Object> {
            // SAFETY: `self.start` points to the object written in this room.
            unsafe { ThinPtr::from_addr(self.start.cast()) }
        }

        /// The first sixteen bytes as two words. Under Miri this fails on a
        /// byte that was left uninitialized.
        #[expect(unsafe_code)]
        fn first_words(&self) -> [u64; 2] {
            // SAFETY: every room is at least sixteen bytes.
            unsafe { self.start.cast::<[u64; 2]>().read() }
        }

        /// Whether a freed tombstone, and nothing left over, is where the
        /// object was.
        fn is_freed_tombstone(&self) -> bool {
            self.first_words() == [0, 0]
        }

        /// How many bytes the object in the room says it is.
        #[expect(unsafe_code)]
        fn size_in_bytes(&self) -> usize {
            // SAFETY: an object was written, and nothing writes it.
            unsafe { self.object().as_ref() }.size_in_bytes()
        }
    }

    impl Drop for Room {
        #[expect(unsafe_code)]
        fn drop(&mut self) {
            // SAFETY: allocated in `of` with this layout.
            unsafe { dealloc(self.start.as_ptr(), self.layout) }
        }
    }

    /// A room of exactly the size of a `$layout` with `$len` elements in its
    /// tail and `$after` bytes after them, and a pointer to the object to
    /// build in it.
    macro_rules! room_for {
        ($layout:ty, $len:expr) => {
            room_for!($layout, $len, 0)
        };
        ($layout:ty, $len:expr, $after:expr) => {{
            let len: usize = $len;
            let scratch = Room::new();
            // SAFETY: only the size of the object is asked, and the scratch
            // is larger than every object of these tests.
            let size = unsafe {
                mem::size_of_val(
                    &*(ptr::slice_from_raw_parts(scratch.start(), len) as *const $layout),
                )
            };
            assert!(size <= scratch.layout.size());
            let room = Room::of((size + $after).next_multiple_of(16));
            let object = ptr::slice_from_raw_parts_mut(room.start(), len) as *mut $layout;
            (room, object)
        }};
    }

    /// Writes a field of an object that is being built.
    macro_rules! set {
        ($object:ident . $field:ident = $value:expr) => {
            // SAFETY: the object is in a room of its size, and nothing else
            // refers to it yet.
            unsafe { (&raw mut (*$object).$field).write($value) }
        };
    }

    /// Writes the elements of the tail of an object that is being built.
    macro_rules! set_tail {
        ($object:ident . $field:ident : $element:ty = $values:expr) => {
            for (index, value) in $values.into_iter().enumerate() {
                // SAFETY: as in `set`, and the tail has this many elements.
                unsafe {
                    (&raw mut (*$object).$field)
                        .cast::<$element>()
                        .add(index)
                        .write(value)
                }
            }
        };
    }

    fn header(layout: ObjectLayout) -> ObjectHeader {
        ObjectHeader::new(layout)
    }

    /// A pointer that is never followed.
    #[expect(unsafe_code)]
    fn nowhere<T: ?Sized>() -> ThinPtr<T> {
        // SAFETY: never dereferenced.
        unsafe { ThinPtr::from_addr(NonNull::dangling()) }
    }

    #[expect(unsafe_code)]
    fn entry() -> EntryPoint {
        // SAFETY: never called.
        unsafe { EntryPoint::from_ptr(NonNull::dangling()) }
    }

    /// A function with `type_params` type parameters and `captures`
    /// captures, in `room`. The parameters are kept by the caller: nothing
    /// that an object does releases the elements of a list.
    #[expect(unsafe_code)]
    fn function(
        room: &Room,
        type_params: &mut [RawFunctionTypeParam],
        captures: u32,
    ) -> ThinPtr<RawFunctionObject> {
        let function = room.start().cast::<RawFunctionObject>();
        set!(function.header = header(ObjectLayout::RawFunction));
        set!(function.entry = entry());
        set!(function.identity = FunctionIdentity::Init);
        set!(function.owner = nowhere());
        set!(
            function.type_args = ArenaList::for_test(
                NonNull::new(type_params.as_mut_ptr()).unwrap(),
                type_params.len() as u64,
            )
        );
        set!(function.capture_count = captures);
        // SAFETY: a function was written at this address.
        unsafe { room.object().cast() }
    }

    fn type_params(count: usize) -> Vec<RawFunctionTypeParam> {
        (0..count)
            .map(|_| RawFunctionTypeParam {
                name: SharedStr::from("T"),
                bounds: ArenaList::for_test(NonNull::dangling(), 0),
            })
            .collect()
    }

    #[test]
    #[expect(unsafe_code)]
    fn entomb_releases_what_a_sized_object_owns() {
        let room = Room::new();
        let bytes = ThinArc::<[u8]>::from(&[1, 2, 3][..]);
        // SAFETY: the room is larger than the object and aligned for it.
        unsafe {
            room.start()
                .cast::<BytesObject>()
                .write(BytesObject::from_arc(bytes.clone()));
        }
        assert_eq!(bytes.strong_count(), 2);
        assert_eq!(room.size_in_bytes(), 32);

        // SAFETY: an object was written, and nothing else refers to it.
        unsafe { room.object().as_mut().entomb() };
        assert!(room.is_freed_tombstone());
        assert_eq!(room.size_in_bytes(), 16);
        // The reference the object had is gone, and this one is not.
        assert_eq!(bytes.strong_count(), 1);
        assert_eq!(&*bytes, [1, 2, 3]);

        // A tombstone owns nothing, so nothing is released a second time.
        // SAFETY: as above.
        unsafe { room.object().as_mut().entomb() };
        assert!(room.is_freed_tombstone());
        assert_eq!(bytes.strong_count(), 1);
    }

    #[test]
    #[expect(unsafe_code)]
    fn entomb_releases_what_the_tail_of_an_object_owns() {
        let names = ["area", "perimeter", "scale"].map(SharedStr::from);
        let (room, interface) = room_for!(InterfaceObject, names.len());
        set!(interface.header = header(ObjectLayout::Interface));
        set!(interface.name = SharedStr::from("Shape"));
        set!(interface.package = nowhere());
        set!(interface.namespace_path = Some(SharedStr::from("geometry")));
        set!(interface.method_count = 3);
        set!(interface.dynamic_rules = AtomicOptionThinPtr::none());
        set_tail!(
            interface.methods: InterfaceMethod = names.iter().map(|name| InterfaceMethod {
                name: name.clone(),
                default_fn: None,
            })
        );
        assert_eq!(room.size_in_bytes(), room.layout.size());
        // SAFETY: an interface was written, and nothing writes it.
        let methods = unsafe { room.object().cast::<InterfaceObject>().as_ref() }.methods();
        assert_eq!(methods.len(), names.len());
        assert_eq!(&*methods[2].name, "scale");

        // SAFETY: an object was written, and nothing else refers to it.
        unsafe { room.object().as_mut().entomb() };
        assert!(room.is_freed_tombstone());
        // Every method gave up its name, the last one too.
        assert_eq!(names.each_ref().map(SharedStr::strong_count), [1, 1, 1]);
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_callable_is_entombed_without_its_function() {
        let (room, closure) = room_for!(ClosureObject, 0);
        set!(closure.header = header(ObjectLayout::Closure));
        set!(closure.entry = entry());
        // The function is gone: reading the length of the captures from it
        // would be a read of memory that is not allocated.
        set!(closure.function = nowhere());

        // SAFETY: an object was written, nothing else refers to it, and a
        // closure owns nothing.
        unsafe { room.object().as_mut().entomb() };
        assert!(room.is_freed_tombstone());
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_moved_object_is_forwarded_and_its_copy_owns_what_it_owned() {
        let old = Room::of(32);
        let bytes = ThinArc::<[u8]>::from(&[1, 2, 3][..]);
        // SAFETY: the room is that of the object.
        unsafe {
            old.start()
                .cast::<BytesObject>()
                .write(BytesObject::from_arc(bytes.clone()));
        }
        let new = Room::of(32);
        // SAFETY: both rooms are of the size of the object, and after the
        // copy the old one is only forwarded.
        unsafe {
            ptr::copy_nonoverlapping(old.start.as_ptr(), new.start.as_ptr(), 32);
            old.object().as_mut().forward(new.object());
        }

        // Where the object was says where it is, and released nothing.
        // SAFETY: a tombstone was written, and nothing writes it.
        let tombstone = unsafe { old.object().cast::<TombstoneObject>().as_ref() };
        assert_eq!(tombstone.header().layout, ObjectLayout::Tombstone);
        assert_eq!(tombstone.forward, Some(new.object()));
        assert_eq!(old.first_words()[0], 0);
        assert_eq!(bytes.strong_count(), 2);
        // SAFETY: the copy is the object, and nothing writes it.
        let moved = unsafe { new.object().cast::<BytesObject>().as_ref() };
        let moved_bytes: Vec<u8> = moved
            .as_atomic_slice()
            .iter()
            .map(|b| b.load(Ordering::Relaxed))
            .collect();
        assert_eq!(moved_bytes, [1, 2, 3]);

        // The copy releases it, once.
        // SAFETY: nothing else refers to the copy.
        unsafe { new.object().as_mut().entomb() };
        assert_eq!(bytes.strong_count(), 1);
    }

    #[test]
    #[expect(unsafe_code)]
    fn an_unsized_layout_is_read_and_its_tail_written_through_accessors() {
        let (room, instance) = room_for!(InstanceObject, 3);
        set!(instance.header = header(ObjectLayout::Instance));
        set!(instance.type_args = 1);
        set!(instance.fields = 2);
        set!(instance.class = nowhere());
        set_tail!(instance.slots: SharedValue = [100, 101, 102].map(|int| SharedValue::new(Value::int(int))));
        assert_eq!(room.size_in_bytes(), room.layout.size());

        // SAFETY: an instance was written, and nothing else refers to it.
        let mut instance = unsafe { room.object().cast::<InstanceObject>().as_mut() };
        let read = instance.as_ref();
        assert_eq!(read.header().layout, ObjectLayout::Instance);
        assert_eq!((*read.type_args(), *read.fields()), (1, 2));
        assert_eq!(*read.class(), nowhere());
        let slots = read.slots();
        assert_eq!(slots.len(), 3);
        assert_eq!(slots[2].get().as_int(), Some(102));
        // A slot is written while the instance is only read.
        // SAFETY: test room slot holding an immediate value, not a GC heap slot.
        assert_eq!(
            unsafe { slots[0].swap_unbarriered(Value::boolean(true)) }.as_int(),
            Some(100)
        );

        *instance.slots_mut()[1].get_mut() = Value::float(0.5);
        let slots = instance.as_ref().slots();
        assert_eq!(slots[0].get().as_boolean(), Some(true));
        assert_eq!(slots[1].get().as_float(), Some(0.5));
        assert_eq!(slots[1].get().as_int(), None);
    }

    #[test]
    #[expect(unsafe_code)]
    fn the_tail_of_a_callable_is_as_long_as_its_function_says() {
        let function_room = Room::new();
        let mut params = type_params(2);
        let function = function(&function_room, &mut params, 1);
        // A sized layout is read through `Deref`.
        // SAFETY: a function was written, and nothing writes it.
        assert_eq!(unsafe { function.as_ref() }.capture_count, 1);

        // Two type arguments and one captured variable.
        let (room, closure) = room_for!(ClosureObject, 3);
        set!(closure.header = header(ObjectLayout::Closure));
        set!(closure.entry = entry());
        set!(closure.function = function);
        // SAFETY: a closure was written, and nothing writes it.
        let read = unsafe { room.object().cast::<ClosureObject>().as_ref() };
        assert_eq!(*read.function(), function);
        assert_eq!(read.captures().len(), 3);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, bound) = room_for!(BoundMethodObject, 2);
        set!(bound.header = header(ObjectLayout::BoundMethod));
        set!(bound.entry = entry());
        set!(bound.function = function);
        set_tail!(bound.type_args: ThinPtr<TypeObject> = [nowhere(), nowhere()]);
        // SAFETY: a bound method was written, and nothing writes it.
        let read = unsafe { room.object().cast::<BoundMethodObject>().as_ref() };
        assert_eq!(read.type_args().len(), 2);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, realized) = room_for!(RealizedFunctionObject, 2);
        set!(realized.header = header(ObjectLayout::RealizedFunction));
        set!(realized.entry = entry());
        set!(realized.function = function);
        set_tail!(realized.type_args: ThinPtr<TypeObject> = [nowhere(), nowhere()]);
        // SAFETY: a realized function was written, and nothing writes it.
        let read = unsafe { room.object().cast::<RealizedFunctionObject>().as_ref() };
        assert_eq!(read.type_args().len(), 2);
        assert_eq!(room.size_in_bytes(), room.layout.size());
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_layout_with_its_count_in_a_field_has_a_tail_of_that_length() {
        let (room, storage) = room_for!(ArrayStorageObject, 3);
        set!(storage.header = header(ObjectLayout::ArrayStorage));
        set!(storage.capacity = 3);
        // SAFETY: here and below, the object named was written, and nothing
        // writes it.
        let read = unsafe { room.object().cast::<ArrayStorageObject>().as_ref() };
        assert_eq!(read.data().len(), 3);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, index) = room_for!(MapIndexObject, 4);
        set!(index.header = header(ObjectLayout::MapIndex));
        set!(index.slot_count = 4);
        let read = unsafe { room.object().cast::<MapIndexObject>().as_ref() };
        assert_eq!(read.slots().len(), 4);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, bigint) = room_for!(BigIntObject, 3);
        set!(bigint.header = header(ObjectLayout::BigInt));
        set!(bigint.limb_count = 3);
        let read = unsafe { room.object().cast::<BigIntObject>().as_ref() };
        assert_eq!(read.limbs().len(), 3);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        // No tail at all: the object is its fields, and nothing is read
        // after them.
        let (room, bigint) = room_for!(BigIntObject, 0);
        set!(bigint.header = header(ObjectLayout::BigInt));
        let read = unsafe { room.object().cast::<BigIntObject>().as_ref() };
        assert!(read.limbs().is_empty());
        assert_eq!(room.size_in_bytes(), 16);

        let (room, tuple) = room_for!(TupleObject, 2);
        set!(tuple.header = header(ObjectLayout::Tuple));
        set!(tuple.len = 2);
        set_tail!(
            tuple.data: TupleSlot = [1, 2].map(|int| TupleSlot {
                ty: nowhere(),
                value: Value::int(int),
            })
        );
        let read = unsafe { room.object().cast::<TupleObject>().as_ref() };
        assert_eq!(read.data().len(), 2);
        assert_eq!(read.data()[1].value.as_int(), Some(2));
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, table) = room_for!(ImplRuleTableObject, 3);
        set!(table.header = header(ObjectLayout::ImplRuleTable));
        set!(table.len = NonZeroU32::new(3).unwrap());
        set_tail!(table.rules: ThinPtr<ImplRuleObject> = [nowhere(), nowhere(), nowhere()]);
        let read = unsafe { room.object().cast::<ImplRuleTableObject>().as_ref() };
        assert_eq!(read.rules().len(), 3);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, instance) = room_for!(RustInstanceObject, 2);
        set!(instance.header = header(ObjectLayout::RustInstance));
        set!(instance.type_args = 2);
        set!(instance.class = nowhere());
        set_tail!(instance.slots: ThinPtr<TypeObject> = [nowhere(), nowhere()]);
        let read = unsafe { room.object().cast::<RustInstanceObject>().as_ref() };
        assert_eq!(read.slots().len(), 2);
        assert_eq!(room.size_in_bytes(), room.layout.size());
    }

    #[test]
    #[expect(unsafe_code)]
    fn the_entries_of_a_map_are_as_long_as_their_records_and_their_hashes() {
        const CAPACITY: usize = 8;
        let (room, entries) =
            room_for!(MapEntriesObject, CAPACITY, CAPACITY * mem::size_of::<u32>());
        set!(entries.header = header(ObjectLayout::MapEntries));
        set!(entries.capacity = CAPACITY as u64);
        // 16 for the fields, 32 for each record and 4 for each hash.
        assert_eq!(room.layout.size(), 304);

        // SAFETY: the entries were written, and nothing writes them.
        let read = unsafe { room.object().cast::<MapEntriesObject>().as_ref() };
        assert_eq!(read.records().len(), CAPACITY);
        assert_eq!(room.size_in_bytes(), 304);
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_declaration_has_a_tail_of_the_length_it_says_and_releases_it() {
        let name = SharedStr::from("Shape");

        let field_names = ["width", "height"].map(SharedStr::from);
        let (room, class) = room_for!(ClassObject, field_names.len());
        set!(class.header = header(ObjectLayout::Class));
        set!(class.field_count = 2);
        set!(class.name = name.clone());
        set_tail!(
            class.fields: ClassField = field_names.iter().map(|field| ClassField {
                name: field.clone(),
                // Owns a box, which Miri sees if the field is not released.
                ty: TyTemplate::<TypeHead>::List(Box::new(TyTemplate::Int)),
                docstring: None,
                attrs: ClassFieldAttributes {
                    description: None,
                    alias: None,
                    skip: false,
                    stream_done: false,
                    must_exist: false,
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                    json_omit_null: false,
                    redact: false,
                    other: (),
                },
            })
        );
        assert_eq!(room.size_in_bytes(), room.layout.size());
        // SAFETY: here and below, the object named was written, and nothing
        // writes it while it is read or refers to it when it is entombed.
        let read = unsafe { room.object().cast::<ClassObject>().as_ref() };
        assert_eq!(read.fields().len(), 2);
        assert_eq!(&*read.fields()[1].name, "height");
        unsafe { room.object().as_mut().entomb() };
        assert_eq!(field_names.each_ref().map(SharedStr::strong_count), [1, 1]);

        let (room, an_enum) = room_for!(EnumObject, 3);
        set!(an_enum.header = header(ObjectLayout::Enum));
        set!(an_enum.count = 3);
        set!(an_enum.name = name.clone());
        set_tail!(an_enum.variants: ThinPtr<EnumVariantObject> = [nowhere(), nowhere(), nowhere()]);
        assert_eq!(room.size_in_bytes(), room.layout.size());
        let read = unsafe { room.object().cast::<EnumObject>().as_ref() };
        assert_eq!(read.variants().len(), 3);
        unsafe { room.object().as_mut().entomb() };

        let handle = ThinArc::new(());
        let (room, host) = room_for!(HostClosureObject, 2);
        set!(host.header = header(ObjectLayout::HostClosure));
        set!(host.entry = entry());
        set!(host.handle = handle.clone());
        set!(host.return_ty = nowhere());
        set!(host.throws_ty = nowhere());
        set!(host.arity = 2);
        set_tail!(host.params: ThinPtr<TypeObject> = [nowhere(), nowhere()]);
        assert_eq!(room.size_in_bytes(), room.layout.size());
        let read = unsafe { room.object().cast::<HostClosureObject>().as_ref() };
        assert_eq!(read.params().len(), 2);
        unsafe { room.object().as_mut().entomb() };
        assert_eq!(handle.strong_count(), 1);

        // Both declarations gave up the name they shared.
        assert_eq!(name.strong_count(), 1);
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_sized_layout_is_written_through_deref() {
        let room = Room::new();
        // SAFETY: the room is larger than an array and aligned for it.
        unsafe {
            room.start().cast::<ArrayObject>().write(ArrayObject {
                header: header(ObjectLayout::Array),
                len: 1,
                ty: nowhere(),
                ptr: nowhere(),
            });
        }

        // SAFETY: an array was written, and nothing else refers to it.
        let mut array = unsafe { room.object().cast::<ArrayObject>().as_mut() };
        array.len += 4;
        assert_eq!(array.as_ref().len, 5);
    }

    #[test]
    #[expect(unsafe_code)]
    fn object_header_lock_preserves_other_flags() {
        let room = Room::of(16);
        let raw = room.start.as_ptr();
        // SAFETY: room is 16 bytes, exclusively owned.
        unsafe { write_header(raw, ObjectLayout::Array) };
        // SAFETY: header was written above.
        let obj = unsafe { room.object().as_ref() };
        assert_eq!(obj.layout(), ObjectLayout::Array);
        assert_eq!(obj.flags(), ObjectHeaderFlags::empty());

        obj.header()
            .flags
            .fetch_or(ObjectHeaderFlags::SLICE_MARK, Ordering::Relaxed);
        // SAFETY: room holds a live object in writable memory.
        assert!(unsafe { try_lock_object(raw) });
        assert!(!unsafe { try_lock_object(raw) });
        assert_eq!(
            obj.flags(),
            ObjectHeaderFlags::SLICE_MARK | ObjectHeaderFlags::LOCKED
        );
        // SAFETY: this thread holds the lock.
        unsafe { unlock_object(raw) };
        assert_eq!(obj.flags(), ObjectHeaderFlags::SLICE_MARK);
        // SAFETY: lock is free.
        unsafe { lock_object(raw) };
        assert!(obj.flags().contains(ObjectHeaderFlags::LOCKED));
        // SAFETY: this thread holds the lock.
        unsafe { unlock_object(raw) };
    }

    #[test]
    #[expect(unsafe_code)]
    fn entomb_drops_rust_instance_payload() {
        use std::{
            any::TypeId,
            sync::atomic::{AtomicUsize, Ordering},
        };

        unsafe extern "C" fn drop_counter(data: *mut core::ffi::c_void) {
            // SAFETY: `data` points to `drops` below.
            let counter = unsafe { &*data.cast::<AtomicUsize>() };
            counter.fetch_add(1, Ordering::Relaxed);
        }

        static DROP_COUNTER_VTABLE: RustPayloadVTable = RustPayloadVTable {
            type_id: TypeId::of::<AtomicUsize>,
            drop_fn: drop_counter,
            clone_fn: None,
            share_fn: None,
            traced: None,
            drops_user_code: false,
        };

        let drops = AtomicUsize::new(0);
        let (room, instance) = room_for!(RustInstanceObject, 1);
        set!(instance.header = header(ObjectLayout::RustInstance));
        set!(instance.type_args = 1);
        set!(instance.class = nowhere());
        // SAFETY: `drops` outlives the entombed object and `DROP_COUNTER_VTABLE` matches it.
        let payload = unsafe {
            RustInstanceData::new(
                (&raw const drops).cast_mut().cast(),
                Some(&DROP_COUNTER_VTABLE),
            )
        };
        set!(instance.payload = payload);
        set_tail!(instance.slots: ThinPtr<TypeObject> = [nowhere()]);

        // SAFETY: object was initialized and nothing else refers to it.
        unsafe { room.object().as_mut().entomb() };
        assert!(room.is_freed_tombstone());
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }
}

#[cfg(test)]
mod forwarding_tests {
    use std::{
        alloc::{Layout, alloc_zeroed, dealloc},
        ptr::NonNull,
        sync::{
            Barrier,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use super::*;

    /// Eight threads race to move one object: exactly one copies it, and every
    /// thread ends up with the copy's address; the copy has no claim left.
    #[test]
    #[expect(unsafe_code)]
    fn one_thread_moves_an_object_and_all_see_where() {
        let layout = Layout::from_size_align(32, 16).unwrap();
        for _ in 0..200 {
            // SAFETY: a nonzero size.
            let (from, copies): (usize, Vec<usize>) = unsafe {
                let from = alloc_zeroed(layout);
                write_header(from, ObjectLayout::Cell);
                from.add(16).write_bytes(0xAB, 16);
                (
                    from as usize,
                    (0..8).map(|_| alloc_zeroed(layout) as usize).collect(),
                )
            };
            let winners = AtomicUsize::new(0);
            let start = Barrier::new(8);
            let seen: Vec<usize> = std::thread::scope(|s| {
                let handles: Vec<_> = copies
                    .iter()
                    .map(|&dst| {
                        let (winners, start) = (&winners, &start);
                        s.spawn(move || {
                            start.wait();
                            // SAFETY: `from` is an object that only this test moves.
                            let obj = unsafe {
                                ThinPtr::<Object>::from_addr(NonNull::new_unchecked(
                                    from as *mut (),
                                ))
                            };
                            match unsafe { obj.claim_forwarding() } {
                                Ok(()) => {
                                    winners.fetch_add(1, Ordering::SeqCst);
                                    // SAFETY: claimed; `dst` is this thread's own buffer.
                                    unsafe {
                                        std::ptr::copy_nonoverlapping(
                                            from as *const u8,
                                            dst as *mut u8,
                                            32,
                                        );
                                        let to = ThinPtr::<Object>::from_addr(
                                            NonNull::new_unchecked(dst as *mut ()),
                                        );
                                        obj.publish_forwarding(to);
                                    }
                                    dst
                                }
                                Err(moved) => moved.addr().as_ptr() as usize,
                            }
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            assert_eq!(winners.load(Ordering::SeqCst), 1);
            assert!(seen.iter().all(|&a| a == seen[0]));
            // SAFETY: the copy is complete and nothing else uses it now.
            unsafe {
                let copy = ThinPtr::<Object>::from_addr(NonNull::new_unchecked(seen[0] as *mut ()));
                assert_eq!(copy.as_ref().layout(), ObjectLayout::Cell);
                assert!(
                    !copy
                        .as_ref()
                        .flags()
                        .contains(ObjectHeaderFlags::FORWARDING)
                );
                assert_eq!(*(seen[0] as *const u8).add(16), 0xAB);
                let old = ThinPtr::<Object>::from_addr(NonNull::new_unchecked(from as *mut ()));
                assert_eq!(old.as_ref().layout(), ObjectLayout::Tombstone);
                dealloc(from as *mut u8, layout);
                for dst in copies {
                    dealloc(dst as *mut u8, layout);
                }
            }
        }
    }
}

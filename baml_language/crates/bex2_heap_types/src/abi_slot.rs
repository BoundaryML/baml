//! Fixed-width 8-byte ABI newtypes and native-width [`FnPtr`] for 32-bit
//! (`wasm32`) and 64-bit targets.
//!
//! Compiled code reads and writes heap objects and runtime structures at byte
//! offsets computed from this crate and `bex2_abi`. Because the compiler may
//! run on a 64-bit host while targeting 32-bit `wasm32`, every pointer-sized
//! field in compiled-code-visible `#[repr(C)]` structs occupies 8 bytes at
//! 8-byte alignment:
//!
//! - On 64-bit targets, [`AbiSlot<T>`] is `#[repr(transparent)]` over `T`.
//! - On 32-bit targets, [`AbiSlot<T>`] is `#[repr(C, align(8))] { value: T, high: u32 }`
//!   with `high == 0` so reading the slot as a little-endian `u64` yields the
//!   exact address or integer.
//!
//! Call sites use dedicated `#[repr(transparent)]` semantic newtypes instead of
//! raw slots (zero runtime overhead — no enum tag, preserving exact 8-byte
//! layout and null niches):
//!
//! - [`AbiPtr<T>`] / [`AbiMutPtr<T>`] — const and mutable raw pointers
//! - [`AbiAtomicPtr<T>`] / [`AbiAtomicUsize`] — atomic pointer and `usize` slots
//! - [`AbiArc<T>`] — `Arc<T>` stored in an ABI struct
//! - [`AbiUsize`] — `usize` stored in an ABI struct
//! - [`AbiFn<F>`] — C ABI function pointer stored in an ABI struct
//! - [`AbiOptRef<'a, T>`] — optional static/borrowed reference in an ABI struct
//! - [`crate::ThinPtr<T>`] / [`crate::EntryPoint`] — heap pointers & compiled entry points
//!
//! Rust-only structures and flat function-pointer tables use [`FnPtr`] directly
//! (4 bytes on `wasm32`, 8 bytes on 64-bit).

use std::{
    ffi::c_void,
    fmt,
    hash::{Hash, Hasher},
    num::{NonZeroU32, NonZeroUsize},
    ops::{Deref, DerefMut},
    ptr::{self, NonNull},
    sync::{
        Arc,
        atomic::{AtomicPtr, AtomicUsize},
    },
};

/// Low-level building block: a pointer-sized `T` stored in 8 bytes at 8-byte
/// alignment on both 32-bit and 64-bit targets.
///
/// Prefer the domain-specific `#[repr(transparent)]` wrappers ([`AbiPtr`],
/// [`AbiMutPtr`], [`AbiAtomicPtr`], [`AbiAtomicUsize`], [`AbiArc`],
/// [`AbiUsize`], [`AbiFn`], [`AbiOptRef`], [`crate::ThinPtr`],
/// [`crate::EntryPoint`]) in struct fields.
#[cfg(target_pointer_width = "64")]
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct AbiSlot<T> {
    value: T,
}

/// Low-level building block: a pointer-sized `T` stored in 8 bytes at 8-byte
/// alignment on both 32-bit and 64-bit targets.
///
/// Prefer the domain-specific `#[repr(transparent)]` wrappers ([`AbiPtr`],
/// [`AbiMutPtr`], [`AbiAtomicPtr`], [`AbiAtomicUsize`], [`AbiArc`],
/// [`AbiUsize`], [`AbiFn`], [`AbiOptRef`], [`crate::ThinPtr`],
/// [`crate::EntryPoint`]) in struct fields.
#[cfg(target_pointer_width = "32")]
#[derive(Clone, Copy)]
#[repr(C, align(8))]
pub struct AbiSlot<T> {
    value: T,
    /// Always zero, so that the slot read as a little-endian `u64` is the value.
    high: u32,
}

impl<T> AbiSlot<T> {
    /// Stores `value` in an 8-byte slot. `T` must be pointer-sized; this is
    /// checked at compile time.
    #[inline]
    pub const fn new(value: T) -> Self {
        const {
            assert!(
                size_of::<T>() == size_of::<usize>() && align_of::<T>() <= 8,
                "AbiSlot holds a pointer-sized value"
            );
        }
        #[cfg(target_pointer_width = "64")]
        {
            Self { value }
        }
        #[cfg(target_pointer_width = "32")]
        {
            Self { value, high: 0 }
        }
    }

    /// The stored value.
    #[inline]
    pub const fn get(self) -> T
    where
        T: Copy,
    {
        self.value
    }

    /// A reference to the stored value, usable in a `const fn`.
    #[inline]
    pub const fn as_inner(&self) -> &T {
        &self.value
    }

    /// The stored value, consuming the slot.
    #[inline]
    pub fn into_inner(self) -> T {
        self.value
    }

    /// Replaces the stored value.
    #[inline]
    pub fn set(&mut self, value: T) {
        self.value = value;
    }
}

impl<T> Deref for AbiSlot<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for AbiSlot<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T: PartialEq> PartialEq for AbiSlot<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl<T: Eq> Eq for AbiSlot<T> {}

impl<T: Hash> Hash for AbiSlot<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.value.hash(state);
    }
}

impl<T: fmt::Debug> fmt::Debug for AbiSlot<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(f)
    }
}

impl<T: Default> Default for AbiSlot<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> From<T> for AbiSlot<T> {
    #[inline]
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

// ============================================================================
// Domain-Specific Zero-Cost `#[repr(transparent)]` ABI Newtypes
// ============================================================================

/// A nullable `*const T` stored in an 8-byte ABI slot on 32- and 64-bit targets.
#[repr(transparent)]
pub struct AbiPtr<T>(AbiSlot<*const T>);

impl<T> Clone for AbiPtr<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for AbiPtr<T> {}
impl<T> PartialEq for AbiPtr<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<T> Eq for AbiPtr<T> {}
impl<T> Hash for AbiPtr<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}
impl<T> fmt::Debug for AbiPtr<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<T> Default for AbiPtr<T> {
    #[inline]
    fn default() -> Self {
        Self::null()
    }
}
impl<T> From<*const T> for AbiPtr<T> {
    #[inline]
    fn from(ptr: *const T) -> Self {
        Self::new(ptr)
    }
}
impl<T> Deref for AbiPtr<T> {
    type Target = *const T;

    #[inline]
    fn deref(&self) -> &*const T {
        &self.0
    }
}
impl<T> DerefMut for AbiPtr<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut *const T {
        &mut self.0
    }
}

impl<T> AbiPtr<T> {
    #[inline]
    pub const fn new(ptr: *const T) -> Self {
        Self(AbiSlot::new(ptr))
    }

    #[inline]
    pub const fn null() -> Self {
        Self::new(ptr::null())
    }

    #[inline]
    pub const fn get(self) -> *const T {
        self.0.get()
    }

    #[inline]
    pub const fn as_ptr(self) -> *const T {
        self.0.get()
    }

    #[inline]
    pub fn is_null(self) -> bool {
        self.0.get().is_null()
    }

    #[inline]
    pub fn set(&mut self, ptr: *const T) {
        self.0.set(ptr);
    }
}

/// A nullable `*mut T` stored in an 8-byte ABI slot on 32- and 64-bit targets.
#[repr(transparent)]
pub struct AbiMutPtr<T>(AbiSlot<*mut T>);

impl<T> Clone for AbiMutPtr<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for AbiMutPtr<T> {}
impl<T> PartialEq for AbiMutPtr<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<T> Eq for AbiMutPtr<T> {}
impl<T> Hash for AbiMutPtr<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}
impl<T> fmt::Debug for AbiMutPtr<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<T> Default for AbiMutPtr<T> {
    #[inline]
    fn default() -> Self {
        Self::null()
    }
}
impl<T> From<*mut T> for AbiMutPtr<T> {
    #[inline]
    fn from(ptr: *mut T) -> Self {
        Self::new(ptr)
    }
}
impl<T> Deref for AbiMutPtr<T> {
    type Target = *mut T;

    #[inline]
    fn deref(&self) -> &*mut T {
        &self.0
    }
}
impl<T> DerefMut for AbiMutPtr<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut *mut T {
        &mut self.0
    }
}

impl<T> AbiMutPtr<T> {
    #[inline]
    pub const fn new(ptr: *mut T) -> Self {
        Self(AbiSlot::new(ptr))
    }

    #[inline]
    pub const fn null() -> Self {
        Self::new(ptr::null_mut())
    }

    #[inline]
    pub const fn get(self) -> *mut T {
        self.0.get()
    }

    #[inline]
    pub const fn as_ptr(self) -> *mut T {
        self.0.get()
    }

    #[inline]
    pub fn is_null(self) -> bool {
        self.0.get().is_null()
    }

    #[inline]
    pub fn set(&mut self, ptr: *mut T) {
        self.0.set(ptr);
    }
}

/// An [`AtomicPtr<T>`] stored in an 8-byte ABI slot on 32- and 64-bit targets.
#[repr(transparent)]
pub struct AbiAtomicPtr<T>(AbiSlot<AtomicPtr<T>>);

impl<T> fmt::Debug for AbiAtomicPtr<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<T> Default for AbiAtomicPtr<T> {
    #[inline]
    fn default() -> Self {
        Self::null()
    }
}
impl<T> Deref for AbiAtomicPtr<T> {
    type Target = AtomicPtr<T>;

    #[inline]
    fn deref(&self) -> &AtomicPtr<T> {
        &self.0
    }
}
impl<T> DerefMut for AbiAtomicPtr<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut AtomicPtr<T> {
        &mut self.0
    }
}

impl<T> AbiAtomicPtr<T> {
    #[inline]
    pub const fn new(ptr: *mut T) -> Self {
        Self(AbiSlot::new(AtomicPtr::new(ptr)))
    }

    #[inline]
    pub const fn null() -> Self {
        Self::new(ptr::null_mut())
    }
}

/// An [`AtomicUsize`] stored in an 8-byte ABI slot on 32- and 64-bit targets.
#[repr(transparent)]
#[derive(Debug, Default)]
pub struct AbiAtomicUsize(AbiSlot<AtomicUsize>);

impl Deref for AbiAtomicUsize {
    type Target = AtomicUsize;

    #[inline]
    fn deref(&self) -> &AtomicUsize {
        &self.0
    }
}
impl DerefMut for AbiAtomicUsize {
    #[inline]
    fn deref_mut(&mut self) -> &mut AtomicUsize {
        &mut self.0
    }
}

impl AbiAtomicUsize {
    #[inline]
    pub const fn new(value: usize) -> Self {
        Self(AbiSlot::new(AtomicUsize::new(value)))
    }
}

/// An [`Arc<T>`] stored in an 8-byte ABI slot on 32- and 64-bit targets.
#[repr(transparent)]
pub struct AbiArc<T>(AbiSlot<Arc<T>>);

impl<T> Clone for AbiArc<T> {
    #[inline]
    fn clone(&self) -> Self {
        Self::new(Arc::clone(&self.0))
    }
}
impl<T: fmt::Debug> fmt::Debug for AbiArc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<T> From<Arc<T>> for AbiArc<T> {
    #[inline]
    fn from(arc: Arc<T>) -> Self {
        Self::new(arc)
    }
}
impl<T> Deref for AbiArc<T> {
    type Target = Arc<T>;

    #[inline]
    fn deref(&self) -> &Arc<T> {
        &self.0
    }
}
impl<T> DerefMut for AbiArc<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Arc<T> {
        &mut self.0
    }
}

impl<T> AbiArc<T> {
    #[inline]
    pub fn new(arc: Arc<T>) -> Self {
        Self(AbiSlot::new(arc))
    }

    #[inline]
    pub fn as_inner(&self) -> &Arc<T> {
        self.0.as_inner()
    }

    #[inline]
    pub fn into_inner(self) -> Arc<T> {
        self.0.into_inner()
    }
}

/// A `usize` stored in an 8-byte ABI slot on 32- and 64-bit targets.
#[repr(transparent)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub struct AbiUsize(AbiSlot<usize>);

impl PartialOrd for AbiUsize {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for AbiUsize {
    #[inline]
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.get().cmp(&other.get())
    }
}
impl From<usize> for AbiUsize {
    #[inline]
    fn from(value: usize) -> Self {
        Self::new(value)
    }
}
impl Deref for AbiUsize {
    type Target = usize;

    #[inline]
    fn deref(&self) -> &usize {
        &self.0
    }
}
impl DerefMut for AbiUsize {
    #[inline]
    fn deref_mut(&mut self) -> &mut usize {
        &mut self.0
    }
}

impl AbiUsize {
    pub const ZERO: Self = Self::new(0);

    #[inline]
    pub const fn new(value: usize) -> Self {
        Self(AbiSlot::new(value))
    }

    #[inline]
    pub const fn get(self) -> usize {
        self.0.get()
    }

    #[inline]
    pub fn set(&mut self, value: usize) {
        self.0.set(value);
    }
}

/// A C-ABI function pointer `F` stored in an 8-byte ABI slot on 32- and 64-bit targets.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct AbiFn<F: Copy>(AbiSlot<F>);

impl<F: Copy> From<F> for AbiFn<F> {
    #[inline]
    fn from(func: F) -> Self {
        Self::new(func)
    }
}
impl<F: Copy> Deref for AbiFn<F> {
    type Target = F;

    #[inline]
    fn deref(&self) -> &F {
        &self.0
    }
}
impl<F: Copy> AbiFn<F> {
    #[inline]
    pub const fn new(func: F) -> Self {
        Self(AbiSlot::new(func))
    }

    #[inline]
    pub const fn get(self) -> F {
        self.0.get()
    }
}

/// An optional shared reference `Option<&'a T>` stored in an 8-byte ABI slot
/// on 32- and 64-bit targets (preserving the null niche).
#[repr(transparent)]
pub struct AbiOptRef<'a, T>(AbiSlot<Option<&'a T>>);

impl<T> Clone for AbiOptRef<'_, T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for AbiOptRef<'_, T> {}
impl<T: fmt::Debug> fmt::Debug for AbiOptRef<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<T> Default for AbiOptRef<'_, T> {
    #[inline]
    fn default() -> Self {
        Self::none()
    }
}
impl<'a, T> Deref for AbiOptRef<'a, T> {
    type Target = Option<&'a T>;

    #[inline]
    #[allow(clippy::ref_option_ref)]
    fn deref(&self) -> &Option<&'a T> {
        &self.0
    }
}

impl<'a, T> AbiOptRef<'a, T> {
    #[inline]
    pub const fn new(value: Option<&'a T>) -> Self {
        Self(AbiSlot::new(value))
    }

    #[inline]
    pub const fn some(value: &'a T) -> Self {
        Self::new(Some(value))
    }

    #[inline]
    pub const fn none() -> Self {
        Self::new(None)
    }

    #[inline]
    pub const fn get(self) -> Option<&'a T> {
        self.0.get()
    }
}

// ============================================================================
// Native-Width Function Pointer & u64 Conversion
// ============================================================================

/// Converts a `u64` length, count or address from a fixed-width layout to a
/// `usize`. Lossless on 64-bit targets; on 32-bit targets it panics if the
/// value does not fit, which means the structure it came from is corrupt.
#[inline]
#[allow(clippy::cast_possible_truncation)]
pub const fn usize_from_u64(n: u64) -> usize {
    assert!(n <= usize::MAX as u64, "u64 length does not fit in usize");
    n as usize
}

/// A compiled code entry point at native pointer width:
/// - **4 bytes** on wasm32 (a non-zero `__indirect_function_table` index),
/// - **8 bytes** on 64-bit targets (a non-null code address).
///
/// `Option<FnPtr>` keeps the null niche (`size_of::<Option<FnPtr>>() == size_of::<usize>()`),
/// and `AbiSlot<FnPtr>` / `AbiSlot<Option<FnPtr>>` are 8 bytes on every target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct FnPtr(NonNull<u8>);

// SAFETY: compiled code entry points are immutable and shared across threads.
#[expect(unsafe_code)]
unsafe impl Send for FnPtr {}
// SAFETY: as above.
#[expect(unsafe_code)]
unsafe impl Sync for FnPtr {}

impl FnPtr {
    /// Wraps a non-null code pointer (or wasm table index with null provenance).
    #[inline]
    pub const fn from_ptr(ptr: NonNull<u8>) -> Self {
        Self(ptr)
    }

    /// Wraps a nullable raw code pointer, returning `None` for null.
    #[inline]
    pub const fn from_raw(ptr: *const c_void) -> Option<Self> {
        match NonNull::new(ptr.cast_mut().cast::<u8>()) {
            Some(nn) => Some(Self(nn)),
            None => None,
        }
    }

    /// Wraps a non-zero wasm indirect-function-table index.
    #[inline]
    pub const fn from_table_index(index: NonZeroU32) -> Self {
        // On 32-bit and 64-bit targets every NonZeroU32 fits losslessly in NonZeroUsize.
        let Some(nz) = NonZeroUsize::new(index.get() as usize) else {
            unreachable!()
        };
        Self(NonNull::without_provenance(nz))
    }

    /// Returns the underlying non-null pointer.
    #[inline]
    pub const fn as_ptr(self) -> NonNull<u8> {
        self.0
    }

    /// Returns the underlying raw `*const c_void`.
    #[inline]
    pub const fn as_raw(self) -> *const c_void {
        self.0.as_ptr().cast_const().cast::<c_void>()
    }

    /// Returns the underlying `u32` indirect-function-table index.
    ///
    /// Intended for wasm32 (and 32-bit stackless tests); panics if the address
    /// does not fit in `u32`.
    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    pub fn as_table_index(self) -> u32 {
        let addr = self.0.as_ptr() as usize;
        u32::try_from(addr)
            .unwrap_or_else(|_| panic!("FnPtr {addr:#x} does not fit in a u32 table index"))
    }
}

const _: () = assert!(size_of::<AbiSlot<usize>>() == 8);
const _: () = assert!(align_of::<AbiSlot<usize>>() == 8);
const _: () = assert!(size_of::<Option<AbiSlot<NonNull<u8>>>>() == 8);
const _: () = assert!(size_of::<AbiPtr<u8>>() == 8 && align_of::<AbiPtr<u8>>() == 8);
const _: () = assert!(size_of::<AbiMutPtr<u8>>() == 8 && align_of::<AbiMutPtr<u8>>() == 8);
const _: () = assert!(size_of::<AbiAtomicPtr<u8>>() == 8 && align_of::<AbiAtomicPtr<u8>>() == 8);
const _: () = assert!(size_of::<AbiAtomicUsize>() == 8 && align_of::<AbiAtomicUsize>() == 8);
const _: () = assert!(size_of::<AbiArc<u8>>() == 8 && align_of::<AbiArc<u8>>() == 8);
const _: () = assert!(size_of::<AbiUsize>() == 8 && align_of::<AbiUsize>() == 8);
const _: () = assert!(size_of::<AbiFn<fn()>>() == 8 && align_of::<AbiFn<fn()>>() == 8);
const _: () = assert!(size_of::<AbiOptRef<'static, u8>>() == 8);
const _: () = assert!(size_of::<FnPtr>() == size_of::<usize>());
const _: () = assert!(size_of::<Option<FnPtr>>() == size_of::<usize>());
const _: () = assert!(size_of::<AbiSlot<FnPtr>>() == 8);
const _: () = assert!(size_of::<AbiSlot<Option<FnPtr>>>() == 8);
const _: () = assert!(size_of::<Option<AbiSlot<FnPtr>>>() == 8);

#[cfg(test)]
mod tests {
    use std::{
        num::NonZeroU32,
        ptr::NonNull,
        sync::{Arc, atomic::Ordering},
    };

    use super::{
        AbiArc, AbiAtomicPtr, AbiAtomicUsize, AbiMutPtr, AbiOptRef, AbiPtr, AbiSlot, AbiUsize,
        FnPtr,
    };

    #[test]
    fn slot_and_wrappers_are_eight_bytes_and_read_as_u64() {
        let mut x = 7u32;
        let p = AbiMutPtr::new(&raw mut x);
        assert_eq!(size_of_val(&p), 8);
        // SAFETY: an `AbiMutPtr` is 8 initialized bytes.
        #[expect(unsafe_code)]
        let raw = unsafe { std::mem::transmute::<AbiMutPtr<u32>, u64>(p) };
        assert_eq!(raw, (&raw mut x) as usize as u64);

        let cp = AbiPtr::new(&raw const x);
        assert_eq!(cp.as_ptr(), &raw const x);
        assert!(!cp.is_null());
        assert!(AbiPtr::<u32>::null().is_null());

        let atomic_ptr = AbiAtomicPtr::new(&raw mut x);
        assert_eq!(atomic_ptr.load(Ordering::Relaxed), &raw mut x);

        let atomic_usize = AbiAtomicUsize::new(123);
        assert_eq!(atomic_usize.load(Ordering::Relaxed), 123);

        let arc = AbiArc::new(Arc::new(99u32));
        assert_eq!(**arc, 99);

        let u = AbiUsize::new(42);
        assert_eq!(u.get(), 42);

        let r = AbiOptRef::some(&x);
        assert_eq!(r.get().copied(), Some(7));
        assert!(AbiOptRef::<u32>::none().get().is_none());

        assert_eq!(size_of::<Option<AbiSlot<NonNull<u32>>>>(), 8);
    }

    #[test]
    fn fn_ptr_table_index_roundtrip() {
        let idx = NonZeroU32::new(42).unwrap();
        let fp = FnPtr::from_table_index(idx);
        assert_eq!(fp.as_table_index(), 42);
        assert_eq!(FnPtr::from_raw(fp.as_raw()), Some(fp));
        assert_eq!(FnPtr::from_raw(std::ptr::null()), None);
        let w = AbiSlot::new(fp);
        assert_eq!(size_of_val(&w), 8);
        assert_eq!(w.get(), fp);
    }
}

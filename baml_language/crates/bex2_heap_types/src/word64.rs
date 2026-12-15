//! [`Word64`] and [`FnPtr`]: fixed-width ABI wrappers and native-width typed
//! code entry points for 32-bit (wasm32) and 64-bit targets.
//!
//! Compiled code reads and writes heap objects and runtime structures at
//! offsets that the emitter takes from this crate and `bex2_abi`. The emitter
//! may run on a 64-bit host while targeting wasm32, so those structures have
//! one byte layout for both pointer widths: every pointer-sized field occupies
//! 8 bytes at 8-byte alignment via [`Word64<T>`]. On a 64-bit target a
//! `Word64<T>` is exactly a `T`. On a 32-bit target it is the `T` in the low
//! four bytes (the targets are little-endian) followed by four zero bytes.
//!
//! Rust-only structures and flat function-pointer tables use [`FnPtr`]
//! directly (4 bytes on wasm32, 8 bytes on 64-bit), while compiled-code-visible
//! `#[repr(C)]` ABI structs wrap it as `Word64<FnPtr>`.

use std::{
    ffi::c_void,
    fmt,
    num::{NonZeroU32, NonZeroUsize},
    ops::{Deref, DerefMut},
    ptr::NonNull,
};

/// A pointer-sized `T` (a pointer, `NonNull`, `AtomicPtr`, `usize`, a function
/// pointer, [`FnPtr`], or a `repr(transparent)` wrapper of one) stored in 8
/// bytes at 8-byte alignment on every target.
///
/// It dereferences to the `T`, so field accesses and method calls go through
/// unchanged. Construct it with [`Word64::new`]. `Option<Word64<NonNull<_>>>`
/// and `Option<Word64<FnPtr>>` keep the null niche and are 8 bytes.
#[cfg(target_pointer_width = "64")]
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Word64<T> {
    value: T,
}

/// A pointer-sized `T` (a pointer, `NonNull`, `AtomicPtr`, `usize`, a function
/// pointer, [`FnPtr`], or a `repr(transparent)` wrapper of one) stored in 8
/// bytes at 8-byte alignment on every target.
///
/// It dereferences to the `T`, so field accesses and method calls go through
/// unchanged. Construct it with [`Word64::new`]. `Option<Word64<NonNull<_>>>`
/// and `Option<Word64<FnPtr>>` keep the null niche and are 8 bytes.
#[cfg(target_pointer_width = "32")]
#[derive(Clone, Copy)]
#[repr(C, align(8))]
pub struct Word64<T> {
    value: T,
    /// Always zero, so that the slot read as a `u64` is the value.
    high: u32,
}

impl<T> Word64<T> {
    /// Stores `value` in an 8-byte slot. `T` must be pointer-sized; this is
    /// checked at compile time.
    #[inline]
    pub const fn new(value: T) -> Self {
        const {
            assert!(
                size_of::<T>() == size_of::<usize>() && align_of::<T>() <= 8,
                "Word64 holds a pointer-sized value"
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
/// and `Word64<FnPtr>` / `Word64<Option<FnPtr>>` are 8 bytes on every target.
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

const _: () = assert!(size_of::<Word64<usize>>() == 8);
const _: () = assert!(align_of::<Word64<usize>>() == 8);
const _: () = assert!(size_of::<Option<Word64<NonNull<u8>>>>() == 8);
const _: () = assert!(size_of::<FnPtr>() == size_of::<usize>());
const _: () = assert!(size_of::<Option<FnPtr>>() == size_of::<usize>());
const _: () = assert!(size_of::<Word64<FnPtr>>() == 8);
const _: () = assert!(size_of::<Word64<Option<FnPtr>>>() == 8);
const _: () = assert!(size_of::<Option<Word64<FnPtr>>>() == 8);

impl<T> Deref for Word64<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Word64<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T: PartialEq> PartialEq for Word64<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl<T: Eq> Eq for Word64<T> {}

impl<T: std::hash::Hash> std::hash::Hash for Word64<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.value.hash(state);
    }
}

impl<T: fmt::Debug> fmt::Debug for Word64<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(f)
    }
}

impl<T: Default> Default for Word64<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> From<T> for Word64<T> {
    #[inline]
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        num::NonZeroU32,
        ptr::NonNull,
        sync::atomic::{AtomicPtr, Ordering},
    };

    use super::{FnPtr, Word64};

    #[test]
    fn slot_is_eight_bytes_and_reads_as_u64() {
        let mut x = 7u32;
        let p = Word64::new(&raw mut x);
        assert_eq!(size_of_val(&p), 8);
        // SAFETY: a `Word64` is 8 initialized bytes.
        #[expect(unsafe_code)]
        let raw = unsafe { std::mem::transmute::<Word64<*mut u32>, u64>(p) };
        assert_eq!(raw, (&raw mut x) as usize as u64);
        let atomic = Word64::new(AtomicPtr::new(&raw mut x));
        assert_eq!(atomic.load(Ordering::Relaxed), &raw mut x);
        assert_eq!(size_of::<Option<Word64<NonNull<u32>>>>(), 8);
    }

    #[test]
    fn fn_ptr_table_index_roundtrip() {
        let idx = NonZeroU32::new(42).unwrap();
        let fp = FnPtr::from_table_index(idx);
        assert_eq!(fp.as_table_index(), 42);
        assert_eq!(FnPtr::from_raw(fp.as_raw()), Some(fp));
        assert_eq!(FnPtr::from_raw(std::ptr::null()), None);
        let w = Word64::new(fp);
        assert_eq!(size_of_val(&w), 8);
        assert_eq!(w.get(), fp);
    }
}

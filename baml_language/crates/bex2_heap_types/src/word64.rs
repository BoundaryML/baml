//! [`Word64`]: a pointer-sized value stored in a fixed 8-byte slot.
//!
//! Compiled code reads and writes heap objects and runtime structures at
//! offsets that the emitter takes from this crate and `bex2_abi`. The emitter
//! may run on a 64-bit host while targeting wasm32, so those structures have
//! one byte layout for both pointer widths: every pointer-sized field occupies
//! 8 bytes at 8-byte alignment. On a 64-bit target a `Word64<T>` is exactly a
//! `T`. On a 32-bit target it is the `T` in the low four bytes (the targets are
//! little-endian) followed by four zero bytes.
//!
//! Because the value is in the low bytes and the high bytes are zero, code that
//! reads the slot as a `usize` or as a `u64` sees the pointer on both widths,
//! which is what the collector's word visitors and the emitter's `i64` loads
//! rely on.

use std::{
    fmt,
    ops::{Deref, DerefMut},
};

/// A pointer-sized `T` (a pointer, `NonNull`, `AtomicPtr`, `usize`, a function
/// pointer, or a `repr(transparent)` wrapper of one) stored in 8 bytes at
/// 8-byte alignment on every target.
///
/// It dereferences to the `T`, so field accesses and method calls go through
/// unchanged. Construct it with [`Word64::new`]. `Option<Word64<NonNull<_>>>`
/// keeps the null niche and is 8 bytes.
#[cfg(target_pointer_width = "64")]
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Word64<T> {
    value: T,
}

/// A pointer-sized `T` (a pointer, `NonNull`, `AtomicPtr`, `usize`, a function
/// pointer, or a `repr(transparent)` wrapper of one) stored in 8 bytes at
/// 8-byte alignment on every target.
///
/// It dereferences to the `T`, so field accesses and method calls go through
/// unchanged. Construct it with [`Word64::new`]. `Option<Word64<NonNull<_>>>`
/// keeps the null niche and is 8 bytes.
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

const _: () = assert!(size_of::<Word64<usize>>() == 8);
const _: () = assert!(align_of::<Word64<usize>>() == 8);
const _: () = assert!(size_of::<Option<Word64<std::ptr::NonNull<u8>>>>() == 8);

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
        ptr::NonNull,
        sync::atomic::{AtomicPtr, Ordering},
    };

    use super::Word64;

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
}

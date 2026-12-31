//! The fixed-width 8-byte [`AbiSlot`] and native-width [`FnPtr`] for 32-bit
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
//! Rust-only structures and flat function-pointer tables use [`FnPtr`] directly
//! (4 bytes on `wasm32`, 8 bytes on 64-bit).

use std::{
    fmt,
    hash::{Hash, Hasher},
    ops::{Deref, DerefMut},
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicPtr, AtomicUsize},
    },
};

/// A pointer-sized `T` stored in 8 bytes at 8-byte alignment on both 32-bit and
/// 64-bit targets, with no enum tag and with the null niche of `T`.
#[derive(Clone, Copy)]
#[cfg_attr(target_pointer_width = "64", repr(transparent))]
#[cfg_attr(target_pointer_width = "32", repr(C, align(8)))]
pub struct AbiSlot<T> {
    value: T,
    /// Always zero, so that the slot read as a little-endian `u64` is the value.
    #[cfg(target_pointer_width = "32")]
    high: u32,
}

impl<T> AbiSlot<T> {
    #[inline]
    pub const fn new(value: T) -> Self {
        const {
            assert!(
                size_of::<T>() == size_of::<usize>() && align_of::<T>() <= 8,
                "AbiSlot holds a pointer-sized value"
            );
        }
        Self {
            value,
            #[cfg(target_pointer_width = "32")]
            high: 0,
        }
    }

    #[inline]
    pub const fn get(self) -> T
    where
        T: Copy,
    {
        self.value
    }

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
    #[inline]
    pub const fn from_ptr(ptr: NonNull<u8>) -> Self {
        Self(ptr)
    }

    #[inline]
    pub const fn as_ptr(self) -> NonNull<u8> {
        self.0
    }
}

const _: () = assert!(size_of::<AbiSlot<usize>>() == 8);
const _: () = assert!(align_of::<AbiSlot<usize>>() == 8);
const _: () = assert!(size_of::<Option<AbiSlot<NonNull<u8>>>>() == 8);
const _: () =
    assert!(size_of::<AbiSlot<*const u8>>() == 8 && align_of::<AbiSlot<*const u8>>() == 8);
const _: () = assert!(size_of::<AbiSlot<*mut u8>>() == 8 && align_of::<AbiSlot<*mut u8>>() == 8);
const _: () =
    assert!(size_of::<AbiSlot<AtomicPtr<u8>>>() == 8 && align_of::<AbiSlot<AtomicPtr<u8>>>() == 8);
const _: () =
    assert!(size_of::<AbiSlot<AtomicUsize>>() == 8 && align_of::<AbiSlot<AtomicUsize>>() == 8);
const _: () = assert!(size_of::<AbiSlot<Arc<u8>>>() == 8 && align_of::<AbiSlot<Arc<u8>>>() == 8);
const _: () = assert!(size_of::<AbiSlot<fn()>>() == 8 && align_of::<AbiSlot<fn()>>() == 8);
const _: () = assert!(
    size_of::<AbiSlot<Option<&'static u8>>>() == 8
        && align_of::<AbiSlot<Option<&'static u8>>>() == 8
);
const _: () = assert!(size_of::<FnPtr>() == size_of::<usize>());
const _: () = assert!(size_of::<Option<FnPtr>>() == size_of::<usize>());
const _: () = assert!(size_of::<AbiSlot<FnPtr>>() == 8);
const _: () = assert!(size_of::<AbiSlot<Option<FnPtr>>>() == 8);
const _: () = assert!(size_of::<Option<AbiSlot<FnPtr>>>() == 8);

#[cfg(test)]
mod tests {
    use std::{
        ptr::NonNull,
        sync::{
            Arc,
            atomic::{AtomicPtr, AtomicUsize, Ordering},
        },
    };

    use super::AbiSlot;

    #[test]
    fn slots_are_eight_bytes_and_read_as_u64() {
        let mut x = 7u32;
        let p = AbiSlot::new(&raw mut x);
        assert_eq!(size_of_val(&p), 8);
        // SAFETY: an `AbiSlot` is 8 initialized bytes.
        #[expect(unsafe_code)]
        let raw = unsafe { std::mem::transmute::<AbiSlot<*mut u32>, u64>(p) };
        assert_eq!(raw, (&raw mut x) as usize as u64);

        let atomic_ptr = AbiSlot::new(AtomicPtr::new(&raw mut x));
        assert_eq!(atomic_ptr.load(Ordering::Relaxed), &raw mut x);

        let atomic_usize = AbiSlot::new(AtomicUsize::new(123));
        assert_eq!(atomic_usize.load(Ordering::Relaxed), 123);

        let arc = AbiSlot::new(Arc::new(99u32));
        assert_eq!(**arc, 99);

        let u = AbiSlot::new(42_usize);
        assert_eq!(u.get(), 42);

        assert_eq!(size_of::<Option<AbiSlot<NonNull<u32>>>>(), 8);
    }
}

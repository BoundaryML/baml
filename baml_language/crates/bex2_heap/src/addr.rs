//! Zero-cost `#[repr(transparent)]` heap address and range newtypes.

use std::fmt;

use bex2_heap_types::CARD_SHIFT;

/// A byte address inside managed heap memory (native virtual address space or
/// wasm32 linear memory).
///
/// `#[repr(transparent)]` over `usize` — zero runtime cost while preventing
/// accidental mixing of addresses, byte lengths, card indices, and block indices.
#[repr(transparent)]
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HeapAddr(usize);

impl HeapAddr {
    pub const ZERO: Self = Self(0);

    #[inline]
    pub const fn new(raw: usize) -> Self {
        Self(raw)
    }

    #[inline]
    pub fn from_ptr<T>(ptr: *const T) -> Self {
        Self(ptr as usize)
    }

    #[inline]
    pub const fn as_usize(self) -> usize {
        self.0
    }

    #[inline]
    pub const fn as_ptr<T>(self) -> *const T {
        self.0 as *const T
    }

    #[inline]
    pub const fn as_mut_ptr<T>(self) -> *mut T {
        self.0 as *mut T
    }

    #[inline]
    #[must_use]
    pub const fn add(self, bytes: usize) -> Self {
        Self(self.0 + bytes)
    }

    #[inline]
    pub const fn checked_add(self, bytes: usize) -> Option<Self> {
        match self.0.checked_add(bytes) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    #[inline]
    pub const fn offset_from(self, base: Self) -> usize {
        self.0 - base.0
    }

    #[inline]
    pub const fn is_aligned_to(self, align: usize) -> bool {
        debug_assert!(align.is_power_of_two());
        (self.0 & (align - 1)) == 0
    }

    #[inline]
    #[must_use]
    pub const fn align_down(self, align: usize) -> Self {
        debug_assert!(align.is_power_of_two());
        Self(self.0 & !(align - 1))
    }

    #[inline]
    pub const fn align_up(self, align: usize) -> Option<Self> {
        debug_assert!(align.is_power_of_two());
        match self.0.checked_add(align - 1) {
            Some(v) => Some(Self(v & !(align - 1))),
            None => None,
        }
    }

    /// 512-byte card index for this address (`addr >> CARD_SHIFT`).
    #[inline]
    pub const fn card_index(self) -> usize {
        self.0 >> CARD_SHIFT
    }
}

impl fmt::Debug for HeapAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HeapAddr({:#x})", self.0)
    }
}

impl From<usize> for HeapAddr {
    #[inline]
    fn from(raw: usize) -> Self {
        Self(raw)
    }
}

impl From<HeapAddr> for usize {
    #[inline]
    fn from(addr: HeapAddr) -> Self {
        addr.0
    }
}

/// Half-open managed address range `[base, end)`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct AddrRange {
    pub base: HeapAddr,
    pub end: HeapAddr,
}

impl AddrRange {
    pub const EMPTY: Self = Self {
        base: HeapAddr::ZERO,
        end: HeapAddr::ZERO,
    };

    #[inline]
    pub const fn new(base: HeapAddr, end: HeapAddr) -> Self {
        Self { base, end }
    }

    #[inline]
    pub const fn from_len(base: HeapAddr, len: usize) -> Self {
        Self {
            base,
            end: base.add(len),
        }
    }

    #[inline]
    pub const fn len(self) -> usize {
        self.end.as_usize().saturating_sub(self.base.as_usize())
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.base.as_usize() >= self.end.as_usize()
    }

    #[inline]
    pub const fn contains(self, addr: HeapAddr) -> bool {
        addr.as_usize() >= self.base.as_usize() && addr.as_usize() < self.end.as_usize()
    }

    #[inline]
    pub const fn contains_range(self, other: Self) -> bool {
        other.base.as_usize() >= self.base.as_usize() && other.end.as_usize() <= self.end.as_usize()
    }

    #[inline]
    pub const fn as_usize_pair(self) -> (usize, usize) {
        (self.base.as_usize(), self.end.as_usize())
    }
}

/// Which generational space owns a managed [`HeapAddr`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeapRegion {
    Nursery,
    OldGen,
    LargeObject,
}

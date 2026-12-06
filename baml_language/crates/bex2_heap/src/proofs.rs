//! Zero-cost compile-time heap access proofs modeled after `bex_heap`'s
//! `PermitProof` / `HeapGuard` discipline.
//!
//! All proof types in this module are zero-sized (`size_of == 0`):
//! - [`NoGc<'h>`]: witnesses that the current mutator is in `RUNNING` state and
//!   cannot trigger an allocation, safepoint, or GC for lifetime `'h` (because
//!   it borrows `&Mutator` while allocating/collecting require `&mut Mutator`).
//! - [`StwGuard<'stw>`]: witnesses that ALL registered mutators are parked at
//!   safepoints or pinned with `SAFEPOINT_STW_HOLD`. Gates all exclusive STW
//!   operations (Minor GC, Major GC, card clearing, Immix block manipulation,
//!   and future STW hot-swapping).
//! - [`FreshNursery<'h>`]: witnesses that an object was just allocated in the
//!   Nursery with no intervening safepoint, allowing barrier-free initialization.
//! - [`ImmediateValue`]: newtype proving a [`Value`] is an immediate scalar
//!   (`NULL`, `OMITTED`, `bool`, `int`, `float`), allowing barrier-free stores.

use std::marker::PhantomData;

use bex2_heap_types::Value;

/// Zero-sized lifetime proof that no GC or safepoint can occur on the current
/// mutator for lifetime `'h`.
///
/// Obtained safely via [`crate::Mutator::no_gc`]. Because allocating, polling
/// safepoints, entering native mode, or collecting all take `&mut Mutator`,
/// Rust's borrow checker forbids holding any `NoGc<'h>`-derived heap borrow
/// across a GC!
#[derive(Clone, Copy, Debug)]
pub struct NoGc<'h> {
    _marker: PhantomData<&'h ()>,
}

const _: () = assert!(std::mem::size_of::<NoGc<'_>>() == 0);

impl NoGc<'_> {
    /// Constructs a [`NoGc`] proof tied to lifetime `'h`.
    ///
    /// # Safety
    /// Caller must guarantee that no STW GC can relocate or reclaim objects
    /// while `'h` is live (typically by borrowing `&'h Mutator`).
    #[inline]
    #[must_use]
    pub const unsafe fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }
}

/// Zero-sized exclusive proof that ALL mutators are stopped at safepoints or
/// pinned with `SAFEPOINT_STW_HOLD`.
///
/// Created ONLY inside [`crate::SafepointCoordinator::with_stop_the_world`] and
/// STW collection paths. Gates all exclusive heap mutations (Minor/Major GC,
/// card-table clearing, Immix block sweeping/defrag, and future STW hot-swap).
pub struct StwGuard<'stw> {
    _marker: PhantomData<&'stw mut ()>,
}

const _: () = assert!(std::mem::size_of::<StwGuard<'_>>() == 0);

impl StwGuard<'_> {
    /// Constructs a [`StwGuard`] proof for the duration of a Stop-The-World pause.
    ///
    /// # Safety
    /// Caller must hold the safepoint coordinator lock with all mutators parked
    /// or pinned with `SAFEPOINT_STW_HOLD`.
    #[inline]
    #[must_use]
    pub(crate) const unsafe fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }
}

/// Zero-sized proof that a newly allocated object resides in the Nursery and no
/// safepoint or allocation has occurred since it was allocated.
///
/// Allows initializing writes to skip the generational write barrier safely.
#[derive(Clone, Copy, Debug)]
pub struct FreshNursery<'h> {
    _marker: PhantomData<&'h ()>,
}

const _: () = assert!(std::mem::size_of::<FreshNursery<'_>>() == 0);

impl FreshNursery<'_> {
    /// Constructs a [`FreshNursery`] proof tied to lifetime `'h`.
    ///
    /// # Safety
    /// Caller must guarantee the associated object was allocated inside the
    /// Nursery (not Old-Gen or LOS) and no GC can run during `'h`.
    #[inline]
    #[must_use]
    pub const unsafe fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }
}

/// A [`Value`] statically verified to be an immediate scalar (never a heap
/// pointer), allowing zero-barrier writes via [`crate::Heap::store_immediate`].
#[derive(Clone, Copy, Debug)]
#[repr(transparent)]
pub struct ImmediateValue(Value);

const _: () = assert!(std::mem::size_of::<ImmediateValue>() == std::mem::size_of::<Value>());

impl ImmediateValue {
    pub const NULL: Self = Self(Value::NULL);
    pub const OMITTED: Self = Self(Value::OMITTED);

    #[inline]
    pub const fn boolean(v: bool) -> Self {
        Self(Value::boolean(v))
    }

    #[inline]
    pub const fn int(v: i64) -> Self {
        Self(Value::int(v))
    }

    #[inline]
    pub const fn float(v: f64) -> Self {
        Self(Value::float(v))
    }

    /// Converts `val` into an [`ImmediateValue`] if `!val.is_object()`.
    #[inline]
    pub const fn try_from_value(val: Value) -> Option<Self> {
        if val.is_object() {
            None
        } else {
            Some(Self(val))
        }
    }

    #[inline]
    pub const fn into_value(self) -> Value {
        self.0
    }
}

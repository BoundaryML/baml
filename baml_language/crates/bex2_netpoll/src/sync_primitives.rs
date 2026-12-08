//! Atomic & synchronization primitives switched between `std::sync` (production)
//! and `loom::sync` (`cfg(baml_loom)`) so Gate 1 `loom` model checks exercise
//! the exact production [`crate::PollDescriptor`] state machine.

#[cfg(not(baml_loom))]
pub(crate) use std::sync::{
    Mutex,
    atomic::{AtomicI64, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence},
};

#[cfg(baml_loom)]
pub(crate) use loom::sync::{
    Mutex,
    atomic::{AtomicI64, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence},
};

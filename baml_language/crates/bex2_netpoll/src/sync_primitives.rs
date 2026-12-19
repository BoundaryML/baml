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

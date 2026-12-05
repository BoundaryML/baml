use std::{
    marker::{PhantomData, PhantomPinned},
    sync::atomic::{AtomicU32, AtomicU64, AtomicUsize},
};

use bitflags::bitflags;

use crate::{Object, ObjectHeader, ObjectLayout, SharedValue, ThinPtr, Value};

#[repr(C, align(16))]
pub struct FutureObject {
    pub(crate) header: ObjectHeader,
    /// Lazy identity hash/ID for map keys & identity comparison.
    pub identity_id: AtomicU32,
    /// `0` pending, `1` ready, `2` error, `3` cancelled.
    pub state: AtomicU64,
    /// What the task returned, or what it threw. `null` until it settles.
    pub value: SharedValue,
    /// The task settling it (opaque handle / pointer, `0` once detached).
    pub task: AtomicU64,
    /// The bits of [`FutureFlags`]. Any task that awaits the future may set
    /// one, at the same time as another.
    pub flags: AtomicU64,
    /// What the error it settled with travels with, for the `await` that
    /// throws it again. `None` until then.
    pub trace: Option<ThinPtr<Object>>,
    /// Intrusive waiter stack head, or [`FUTURE_WAITERS_CLOSED`] (`1`) once settled.
    pub waiters: AtomicUsize,
}
const _: () = assert!(::core::mem::size_of::<FutureObject>() == 64);
const _: () = assert!(::core::mem::offset_of!(FutureObject, identity_id) == 4);
const _: () = assert!(::core::mem::offset_of!(FutureObject, state) == 8);
const _: () = assert!(::core::mem::offset_of!(FutureObject, value) == 16);
const _: () = assert!(::core::mem::offset_of!(FutureObject, task) == 32);
const _: () = assert!(::core::mem::offset_of!(FutureObject, flags) == 40);
const _: () = assert!(::core::mem::offset_of!(FutureObject, trace) == 48);
const _: () = assert!(::core::mem::offset_of!(FutureObject, waiters) == 56);

impl FutureObject {
    pub const fn new(task: u64) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Future),
            identity_id: AtomicU32::new(0),
            state: AtomicU64::new(FUTURE_PENDING),
            value: SharedValue::new(Value::NULL),
            task: AtomicU64::new(task),
            flags: AtomicU64::new(0),
            trace: None,
            waiters: AtomicUsize::new(0),
        }
    }
}

/// The state of a pending future whose task has not settled yet.
pub const FUTURE_PENDING: u64 = 0;
/// The state of a future whose task returned.
pub const FUTURE_READY: u64 = 1;
/// The state of a future whose task threw.
pub const FUTURE_ERROR: u64 = 2;
/// The state of a future whose task was cancelled.
pub const FUTURE_CANCELLED: u64 = 3;
/// Mask for the 2-bit settlement state inside [`FutureObject::state`].
pub const FUTURE_STATE_MASK: u64 = 3;
/// Alias for [`FUTURE_STATE_MASK`].
pub const FUTURE_SETTLED: u64 = 3;
/// Sentinel written into [`FutureObject::waiters`] once the future settles.
pub const FUTURE_WAITERS_CLOSED: usize = 1;

bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct FutureFlags: u64 {
        /// An `await` has thrown the error the future settled with.
        const OBSERVED = 1 << 0;
    }
}

/// A task of the scheduler. Not a heap object: the collector leaves the
/// address alone.
#[repr(C)]
pub struct Task {
    _opaque: [u8; 0],
    _not_send_sync_unpin: PhantomData<(*mut u8, PhantomPinned)>,
}

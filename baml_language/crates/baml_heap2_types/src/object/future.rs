use std::{
    marker::{PhantomData, PhantomPinned},
    ptr::NonNull,
    sync::atomic::AtomicU64,
};

use bitflags::bitflags;

use crate::{Object, ObjectHeader, SharedValue, ThinPtr};

#[repr(C, align(16))]
pub struct FutureObject {
    pub(crate) header: ObjectHeader,
    /// While the task has not finished, zero or the address of the first task
    /// waiting. Then [`FUTURE_READY`] or [`FUTURE_ERROR`], written once with
    /// `value` already in place: a reader loads the state first, then the
    /// value.
    pub state: AtomicU64,
    /// What the task returned, or what it threw. `null` until it settles.
    pub value: SharedValue,
    /// The task settling it.
    pub task: Option<NonNull<Task>>,
    /// The bits of [`FutureFlags`]. Any task that awaits the future may set
    /// one, at the same time as another.
    pub flags: AtomicU64,
    /// What the error it settled with travels with, for the `await` that
    /// throws it again. `None` until then.
    pub trace: Option<ThinPtr<Object>>,
}
const _: () = assert!(::core::mem::size_of::<FutureObject>() == 64);
const _: () = assert!(::core::mem::offset_of!(FutureObject, value) == 16);

/// The state of a future whose task returned.
pub const FUTURE_READY: u64 = 1;
/// The state of a future whose task threw.
pub const FUTURE_ERROR: u64 = 2;
/// The bits of the state that say it is settled. Tasks are aligned, so the
/// address of a waiting task has neither.
pub const FUTURE_SETTLED: u64 = 3;

bitflags! {
    #[derive(Clone, Copy)]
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

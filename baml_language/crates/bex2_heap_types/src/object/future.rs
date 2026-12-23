use std::{
    ffi::c_void,
    marker::{PhantomData, PhantomPinned},
    sync::atomic::{AtomicU32, AtomicU64},
};

use bitflags::bitflags;

use crate::{AbiPtr, Object, ObjectHeader, ObjectLayout, SharedValue, ThinPtr, TypeObject, Value};

#[repr(C, align(16))]
pub struct FutureObject {
    pub(crate) header: ObjectHeader,
    /// Lazily assigned unique identity id (`0` = unassigned).
    pub identity_id: AtomicU32,
    /// While the task has not finished, zero or the address of the first task
    /// waiting. Then [`FUTURE_READY`], [`FUTURE_ERROR`], or [`FUTURE_CANCELLED`],
    /// written once with `value` already in place: a reader loads the state
    /// first, then the value.
    pub state: AtomicU64,
    /// What the task returned, or what it threw. `null` until it settles.
    pub value: SharedValue,
    /// The packed handle of the task settling it (`generation << 32 | slab
    /// index`, see `bex2_scheduler::pack_task_handle`), or zero. Cleared
    /// atomically when the future settles or cancels.
    pub task: AtomicU64,
    /// The bits of [`FutureFlags`]. Any task that awaits the future may set
    /// one, at the same time as another.
    pub flags: AtomicU64,
    /// What the error it settled with travels with, for the `await` that
    /// throws it again. `None` until then.
    pub trace: Option<ThinPtr<Object>>,
    /// Realized `Future<T, E>` runtime type of this future, or `None` for
    /// internal package-init/untyped futures.
    pub ty: Option<ThinPtr<TypeObject>>,
}
const _: () = assert!(::core::mem::size_of::<FutureObject>() == 64);
const _: () = assert!(::core::mem::offset_of!(FutureObject, identity_id) == 4);
const _: () = assert!(::core::mem::offset_of!(FutureObject, state) == 8);
const _: () = assert!(::core::mem::offset_of!(FutureObject, value) == 16);
const _: () = assert!(::core::mem::offset_of!(FutureObject, task) == 32);
const _: () = assert!(::core::mem::offset_of!(FutureObject, ty) == 56);

impl FutureObject {
    pub const fn new(task: u64) -> Self {
        Self::with_ty(task, None)
    }

    pub const fn with_ty(task: u64, ty: Option<ThinPtr<TypeObject>>) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Future),
            identity_id: AtomicU32::new(0),
            state: AtomicU64::new(0),
            value: SharedValue::new(Value::null()),
            task: AtomicU64::new(task),
            flags: AtomicU64::new(0),
            trace: None,
            ty,
        }
    }
}

/// The state of a future whose task returned.
pub const FUTURE_READY: u64 = 1;
/// The state of a future whose task threw.
pub const FUTURE_ERROR: u64 = 2;
/// The state of a future whose task was cancelled.
pub const FUTURE_CANCELLED: u64 = 3;
/// The bits of the state that say it is settled. Tasks are aligned, so the
/// address of a waiting task has neither.
pub const FUTURE_SETTLED: u64 = 3;

bitflags! {
    #[derive(Clone, Copy)]
    pub struct FutureFlags: u64 {
        /// An `await` has thrown the error the future settled with.
        const OBSERVED = 1 << 0;
        /// Single-writer settlement latch claimed before publishing `value` and `trace`.
        const SETTLING = 1 << 1;
    }
}

/// A task of the scheduler. Not a heap object: the collector leaves the
/// address alone.
#[repr(C)]
pub struct OpaqueBexTask {
    _opaque: [u8; 0],
    _not_send_sync_unpin: PhantomData<(*mut u8, PhantomPinned)>,
}

/// A BAML call that a Rust function started, filled by `baml_native_rt_call_start`.
#[repr(C)]
#[derive(Debug, Default)]
pub struct StartedCall {
    /// `FutureObject::task` of the call, for cancelling it.
    pub task: u64,
    /// The scheduler that runs it.
    pub scheduler: AbiPtr<c_void>,
    /// Root slot, in the Rust function's async operation, of its future and
    /// later its result.
    pub slot: u32,
}

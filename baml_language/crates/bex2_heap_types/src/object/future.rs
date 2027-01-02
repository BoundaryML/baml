use std::{
    ffi::c_void,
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
    pub value: SharedValue,
    /// The packed handle of the task settling it (`generation << 32 | slab
    /// index`, see `bex2_scheduler::pack_task_handle`), or zero. Cleared
    /// atomically when the future settles or cancels.
    pub task: AtomicU64,
    pub flags: AtomicU64,
    pub trace: Option<ThinPtr<Object>>,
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

pub const FUTURE_READY: u64 = 1;
pub const FUTURE_ERROR: u64 = 2;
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
        /// The owning `Future` handle was dropped deterministically (`baml_rt_drop_step`).
        const HANDLE_DROPPED = 1 << 2;
        /// The settled payload (`value`/`error`) was claimed for deterministic drop
        /// (either by `baml_rt_drop_step` or by the settling task after observing
        /// `HANDLE_DROPPED`).
        const PAYLOAD_DROPPED = 1 << 3;
    }
}

/// A BAML call that a Rust function started, filled by `baml_native_rt_call_start`.
#[repr(C)]
#[derive(Debug, Default)]
pub struct StartedCall {
    pub task: u64,
    pub scheduler: AbiPtr<c_void>,
    /// Root slot, in the Rust function's async operation, of its future and
    /// later its result.
    pub slot: u32,
}

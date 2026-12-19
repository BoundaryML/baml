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
    pub identity_id: AtomicU32,
    pub state: AtomicU64,
    pub value: SharedValue,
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
pub const FUTURE_SETTLED: u64 = 3;

bitflags! {
    #[derive(Clone, Copy)]
    pub struct FutureFlags: u64 {
        const OBSERVED = 1 << 0;
        const SETTLING = 1 << 1;
    }
}

#[repr(C)]
pub struct OpaqueBexTask {
    _opaque: [u8; 0],
    _not_send_sync_unpin: PhantomData<(*mut u8, PhantomPinned)>,
}

#[repr(C)]
#[derive(Debug, Default)]
pub struct StartedCall {
    pub task: u64,
    pub scheduler: AbiPtr<c_void>,
    pub slot: u32,
}

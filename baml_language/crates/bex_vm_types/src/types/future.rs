use std::{
    cell::UnsafeCell,
    fmt::Display,
    mem::MaybeUninit,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU8, Ordering},
    },
};

use borsh::{BorshDeserialize, BorshSerialize};
use tokio_util::sync::CancellationToken;

use crate::{RealizedTy, Value, errors::StackFrame};

pub type FutureInternalError = Box<dyn std::error::Error + Send + Sync>;

#[repr(C)]
pub struct Future {
    state: AtomicU8,
    flags: AtomicU8,
    id: FutureId,
    types: Box<FutureOutputTypes>,
    value: UnsafeCell<MaybeUninit<Value>>,
    error_trace: Arc<OnceLock<Arc<[StackFrame]>>>,
    pub cancel: CancellationToken,
    ready: Arc<tokio::sync::SetOnce<Result<(), FutureInternalError>>>,
}

unsafe impl Send for Future {}
unsafe impl Sync for Future {}

impl BorshSerialize for Future {
    fn serialize<W: std::io::Write>(&self, _writer: &mut W) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Future cannot be serialized",
        ))
    }
}

impl BorshDeserialize for Future {
    fn deserialize_reader<R: std::io::Read>(_reader: &mut R) -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Future cannot be deserialized",
        ))
    }
}

const _: () = {
    const fn assert_copy<T: Copy>() {}
    assert_copy::<Value>();
};

#[repr(u8)]
enum FutureTag {
    Pending = 0,
    Ready = 1,
    Error = 2,
    Cancelled = 3,
    InternalError = 4,
}

const FUTURE_FLAG_OBSERVED: u8 = 1 << 0;
const FUTURE_FLAG_CANCELLED: u8 = 1 << 1;
const FUTURE_FLAG_REPORTED: u8 = 1 << 2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FutureRead {
    Pending(FutureId),

    Ready(Value),

    Error(Value),

    Cancelled,

    InternalError(FutureId),
}

impl Display for FutureRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FutureRead::Pending(id) => {
                write!(f, "<pending: future #{}>", id.id)
            }
            FutureRead::Ready(value) => write!(f, "<ready: {value}>"),
            FutureRead::Error(value) => write!(f, "<error: {value}>"),
            FutureRead::Cancelled => write!(f, "<cancelled>"),
            FutureRead::InternalError(id) => {
                write!(f, "<internal error: future #{}>", id.id)
            }
        }
    }
}

impl Future {
    pub fn pending(
        id: FutureId,
        returns: RealizedTy,
        throws: RealizedTy,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            state: AtomicU8::new(FutureTag::Pending as u8),
            flags: AtomicU8::new(0),
            id,
            types: Box::new(FutureOutputTypes { returns, throws }),
            value: UnsafeCell::new(MaybeUninit::uninit()),
            error_trace: Arc::new(OnceLock::new()),
            cancel,
            ready: Arc::new(tokio::sync::SetOnce::new()),
        }
    }

    pub fn ready_waiter(&self) -> Arc<tokio::sync::SetOnce<Result<(), FutureInternalError>>> {
        Arc::clone(&self.ready)
    }

    pub fn id(&self) -> FutureId {
        self.id
    }

    pub fn returns(&self) -> &RealizedTy {
        &self.types.returns
    }

    pub fn visit_heads(&self, f: &mut impl FnMut(&crate::TypeHead)) {
        self.types.returns.visit_heads(f);
        self.types.throws.visit_heads(f);
    }

    pub fn visit_heads_mut(&mut self, f: &mut impl FnMut(&mut crate::TypeHead)) {
        self.types.returns.visit_heads_mut(f);
        self.types.throws.visit_heads_mut(f);
    }

    pub fn throws(&self) -> &RealizedTy {
        &self.types.throws
    }

    pub fn read(&self) -> FutureRead {
        let tag = self.state.load(Ordering::Acquire);
        match tag {
            t if t == FutureTag::Pending as u8 => FutureRead::Pending(self.id),
            t if t == FutureTag::Ready as u8 => {
                let v = unsafe { (*self.value.get()).assume_init_read() };
                FutureRead::Ready(v)
            }
            t if t == FutureTag::Error as u8 => {
                let v = unsafe { (*self.value.get()).assume_init_read() };
                FutureRead::Error(v)
            }
            t if t == FutureTag::Cancelled as u8 => FutureRead::Cancelled,
            t if t == FutureTag::InternalError as u8 => FutureRead::InternalError(self.id),
            other => unreachable!("invalid Future discriminant byte: {other}"),
        }
    }

    pub fn mark_observed(&self) {
        self.flags.fetch_or(FUTURE_FLAG_OBSERVED, Ordering::AcqRel);
    }

    pub(crate) fn measure(&self, meter: &mut crate::Meter) {
        meter.bytes(size_of::<FutureOutputTypes>());
        meter.shared(&self.ready, |_| {});
        meter.shared(&self.error_trace, |meter| {
            if let Some(trace) = self.error_trace.get() {
                meter.shared(trace, |_| {});
            }
        });
    }

    pub fn is_observed(&self) -> bool {
        self.flags.load(Ordering::Acquire) & FUTURE_FLAG_OBSERVED != 0
    }

    pub fn was_cancelled(&self) -> bool {
        self.flags.load(Ordering::Acquire) & FUTURE_FLAG_CANCELLED != 0
    }

    pub fn mark_cancelled(&self) {
        self.flags.fetch_or(FUTURE_FLAG_CANCELLED, Ordering::AcqRel);
    }

    pub fn try_mark_reported(&self) -> bool {
        self.flags.fetch_or(FUTURE_FLAG_REPORTED, Ordering::AcqRel) & FUTURE_FLAG_REPORTED == 0
    }

    pub fn error_trace(&self) -> Vec<StackFrame> {
        self.error_trace
            .get()
            .map(Arc::as_ref)
            .unwrap_or_default()
            .to_vec()
    }

    pub unsafe fn value_mut_for_fixup(&mut self) -> Option<&mut Value> {
        let tag = *self.state.get_mut();
        if tag == FutureTag::Ready as u8 || tag == FutureTag::Error as u8 {
            Some(unsafe { (*self.value.get()).assume_init_mut() })
        } else {
            None
        }
    }

    pub unsafe fn settle_ready(&self, value: Value) -> bool {
        unsafe { (*self.value.get()).write(value) };
        match self.state.compare_exchange(
            FutureTag::Pending as u8,
            FutureTag::Ready as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {
                let _ = self.ready.set(Ok(()));
                true
            }
            Err(_) => {
                unsafe { *self.value.get() = MaybeUninit::uninit() };
                false
            }
        }
    }

    pub unsafe fn settle_error(&self, value: Value, trace: Vec<StackFrame>) -> bool {
        let _ = self.error_trace.set(Arc::from(trace));
        unsafe { (*self.value.get()).write(value) };
        let transitioned = self.state.compare_exchange(
            FutureTag::Pending as u8,
            FutureTag::Error as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        match transitioned {
            Ok(_) => {
                let _ = self.ready.set(Ok(()));
                true
            }
            Err(_) => {
                unsafe { *self.value.get() = MaybeUninit::uninit() };
                false
            }
        }
    }

    pub fn settle_cancelled(&self) -> bool {
        match self.state.compare_exchange(
            FutureTag::Pending as u8,
            FutureTag::Cancelled as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {
                self.cancel.cancel();
                let _ = self.ready.set(Ok(()));
                true
            }
            Err(_) => false,
        }
    }

    pub fn request_cancel(&self) -> bool {
        let previous = self.flags.fetch_or(FUTURE_FLAG_CANCELLED, Ordering::AcqRel);
        if previous & FUTURE_FLAG_CANCELLED != 0 || !matches!(self.read(), FutureRead::Pending(_)) {
            return false;
        }
        self.cancel.cancel();
        true
    }

    pub fn settle_internal_error(&self, err: FutureInternalError) -> bool {
        match self.state.compare_exchange(
            FutureTag::Pending as u8,
            FutureTag::InternalError as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {
                let _ = self.ready.set(Err(err));
                true
            }
            Err(_) => false,
        }
    }
}

impl Clone for Future {
    fn clone(&self) -> Self {
        let read = self.read();
        let cloned = Self {
            state: AtomicU8::new(0),
            flags: AtomicU8::new(self.flags.load(Ordering::Acquire)),
            id: self.id,
            types: self.types.clone(),
            value: UnsafeCell::new(MaybeUninit::uninit()),
            error_trace: Arc::clone(&self.error_trace),
            cancel: self.cancel.clone(),
            ready: Arc::clone(&self.ready),
        };
        let tag: u8 = match read {
            FutureRead::Pending(_) => FutureTag::Pending as u8,
            FutureRead::Ready(v) => {
                unsafe { (*cloned.value.get()).write(v) };
                FutureTag::Ready as u8
            }
            FutureRead::Error(v) => {
                unsafe { (*cloned.value.get()).write(v) };
                FutureTag::Error as u8
            }
            FutureRead::Cancelled => FutureTag::Cancelled as u8,
            FutureRead::InternalError(_) => FutureTag::InternalError as u8,
        };
        cloned.state.store(tag, Ordering::Release);
        cloned
    }
}

impl std::fmt::Debug for Future {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.read() {
            FutureRead::Pending(id) => f.debug_tuple("Pending").field(&id).finish(),
            FutureRead::Ready(v) => f.debug_tuple("Ready").field(&v).finish(),
            FutureRead::Error(v) => f.debug_tuple("Error").field(&v).finish(),
            FutureRead::Cancelled => f.write_str("Cancelled"),
            FutureRead::InternalError(id) => f.debug_tuple("InternalError").field(&id).finish(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct FutureId {
    id: usize,
}

impl std::fmt::Display for FutureId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.id.fmt(f)
    }
}

impl FutureId {
    pub fn from_usize(id: usize) -> Self {
        Self { id }
    }

    pub fn as_usize(self) -> usize {
        self.id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum FutureType {
    Any,
    Pending,
    Ready,
    Error,
    Cancelled,
    InternalError,
}

impl FutureType {
    pub fn of(future: &Future) -> Self {
        match future.read() {
            FutureRead::Pending(_) => Self::Pending,
            FutureRead::Ready(_) => Self::Ready,
            FutureRead::Error(_) => Self::Error,
            FutureRead::Cancelled => Self::Cancelled,
            FutureRead::InternalError(_) => Self::InternalError,
        }
    }
}

impl std::fmt::Display for FutureType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FutureType::Any => write!(f, "any"),
            FutureType::Pending => write!(f, "pending"),
            FutureType::Ready => write!(f, "ready"),
            FutureType::Error => write!(f, "error"),
            FutureType::Cancelled => write!(f, "cancelled"),
            FutureType::InternalError => write!(f, "internal_error"),
        }
    }
}

impl From<&Future> for FutureType {
    fn from(value: &Future) -> Self {
        Self::of(value)
    }
}

#[derive(Clone)]
struct FutureOutputTypes {
    returns: RealizedTy,
    throws: RealizedTy,
}

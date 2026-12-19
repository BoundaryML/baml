mod asynch;
mod baml;
#[doc(hidden)]
mod define;
mod errors;
mod expected;
pub mod glue;
mod json;
mod refs;
mod values;

use std::{ffi::c_void, marker::PhantomData};

pub(crate) use asynch::polling_worker;
pub use asynch::{Access, AsyncBaml};
pub use baml::{Baml, Handle, RefMut, Type};
pub use errors::{
    AllocFailure, AnyError, AssertionFailed, CallError, Cancelled, DivisionByZero, Exit,
    HostContractViolation, HostUnavailable, IndexOutOfBounds, Integer, InvalidFieldAccess,
    MapKeyNotFound, NegativeBitShift, Panic, SdkPanic, StackOverflow, Todo, Unreachable, UserPanic,
};
#[doc(hidden)]
pub use expected::Expected;
use expected::Part;
pub use json::{Json, JsonRef};
pub use refs::{Iter, MapIter, Ref};
pub use values::RustObject;

use crate::{
    __glue::{self, RawVal},
    BamlCtx, ffi,
};
pub use crate::{Any, Array, BamlBytes, BamlStr, BigInt, Bytes, Map, Str, TypeKind, is_cancelled};
#[cfg(feature = "tokio")]
pub use crate::{Elapsed, sleep, timeout};

type Names<T> = PhantomData<fn() -> T>;

pub struct Func<A, B, E = !>(Names<(A, B, E)>);

pub unsafe trait BamlType: Sized + 'static {
    type Ref<'a>: Decode<Reading<'a>>;
    type Held<'s>: Decode<Holding<'s>> + IntoBaml<Self> + Send;
    type Arg<'h>: IntoBaml<Self>;

    const EXACT: bool;

    unsafe fn type_object(ctx: *mut BamlCtx) -> RawVal;
}

#[diagnostic::on_unimplemented(
    message = "`cast` cannot check for `{Self}`",
    note = "a list, map or tuple does not say cheaply what is in it. Cast to `Array<Any>` or \
            `Map<Str, Any>`, and then cast each item"
)]
pub unsafe trait Cast: BamlType {
    unsafe fn matches(raw: RawVal) -> bool;
}

pub unsafe trait Decode<C: Copy>: Sized {
    unsafe fn decode(cx: C, raw: RawVal) -> Self;
}

#[diagnostic::on_unimplemented(message = "`{Self}` is not a value for `{T}` in BAML")]
pub unsafe trait IntoBaml<T>: Sized {
    unsafe fn pin(&mut self, _roots: Roots) {}

    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal;
}

pub unsafe trait ReadOwned<T>: Sized {
    unsafe fn read(raw: RawVal, depth: Depth) -> Self;
}

#[derive(Clone, Copy)]
pub struct Depth(u16);

impl Depth {
    pub const START: Self = Self(128);

    #[must_use]
    pub fn down(self) -> Self {
        Self(
            self.0
                .checked_sub(1)
                .expect("the BAML value is nested too deeply to copy"),
        )
    }
}

pub unsafe trait Class: BamlType {
    type Fields<'a>;
    type FieldsMut<'b, 's: 'b>;

    fn class() -> *const u8;
}

pub trait RustClass<Pkg>: Send + Sync + 'static {
    fn class() -> RustClassObject;
}

#[derive(Clone, Copy)]
pub struct RustClassObject(*const u8);

impl RustClassObject {
    #[must_use]
    pub unsafe fn new(class: *const u8) -> Self {
        Self(class)
    }
}

#[derive(Clone, Copy)]
pub struct Reading<'a>(PhantomData<&'a ()>);

#[derive(Clone, Copy)]
pub struct Holding<'s> {
    roots: Roots,
    _scope: PhantomData<&'s ()>,
}

#[derive(Clone, Copy)]
pub struct Roots {
    ctx: *mut BamlCtx,
    op: *mut c_void,
}

impl Roots {
    unsafe fn hold(self, raw: RawVal) -> u32 {
        if self.op.is_null() {
            let slot = unsafe { __glue::push_root_raw(self.ctx, raw) };
            u32::try_from(slot).expect("too many BAML handles")
        } else {
            unsafe { ffi::baml_native_rt_async_root_push(self.op, &raw const raw) }
        }
    }

    unsafe fn get(self, slot: u32) -> RawVal {
        if self.op.is_null() {
            return unsafe { __glue::get_root_raw(self.ctx, slot as usize) };
        }
        let mut raw = RawVal::NULL;
        unsafe { ffi::baml_native_rt_async_root_get(self.op, slot, &raw mut raw) };
        raw
    }

    unsafe fn with_worker_slot<R>(self, slot: u32, f: impl FnOnce(usize) -> R) -> R {
        let _guard = unsafe { __glue::RootMarkGuard::enter(self.ctx) };
        f(if self.op.is_null() {
            slot as usize
        } else {
            unsafe { __glue::push_root_raw(self.ctx, self.get(slot)) }
        })
    }

    const fn holding<'s>(self) -> Holding<'s> {
        Holding {
            roots: self,
            _scope: PhantomData,
        }
    }
}

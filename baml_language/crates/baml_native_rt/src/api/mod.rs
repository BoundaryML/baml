//! What a user's Rust function works with: `Ref`, `Handle`, `Baml`,
//! `AsyncBaml` and the values that go in and out.
//!
//! The generated crate of a package re-exports this module and adds the
//! package's own classes. Standard library crates still use the older types in
//! the crate root.
//!
//! The rules that keep this safe:
//!
//! - The collector moves objects, but only runs while an object is created or
//!   changed, or in `allow_gc`. All need `&mut Baml`, so no [`Ref`] is alive then.
//! - A [`Handle`] is an index into a table of roots, which the collector
//!   updates. Its lifetime ends with the scope that owns the table entry.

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

/// Names a type without owning one, so it changes neither `Send` nor `Drop`.
type Names<T> = PhantomData<fn() -> T>;

/// The type of a BAML function value. `A` is a tuple of the parameters, and `E`
/// is the error the function throws.
pub struct Func<A, B, E = !>(Names<(A, B, E)>);

/// A BAML type, as it is written inside `Array`, `Map` and `Func`.
///
/// # Safety
/// `Ref` and `Held` must decode every value that the BAML type allows.
pub unsafe trait BamlType: Sized + 'static {
    /// What reading such a value gives, such as `Ref<'a, User>` or `i64`.
    type Ref<'a>: Decode<Reading<'a>>;
    /// What code with a [`Baml`] receives, such as `Handle<'s, User>` or `i64`.
    type Held<'s>: Decode<Holding<'s>> + IntoBaml<Self> + Send;
    /// What is written into a list, map or field, such as `&Handle<'h, User>`.
    type Arg<'h>: IntoBaml<Self>;

    /// Whether this says all there is to know about the BAML type. If not, a
    /// value is checked when it goes back to BAML.
    const EXACT: bool;

    /// The runtime's object for this type, or null if it is not `EXACT`.
    ///
    /// # Safety
    /// `ctx` must be the running worker. This may run the collector.
    unsafe fn type_object(ctx: *mut BamlCtx) -> RawVal;
}

/// A type that [`Ref::<Any>::cast`](Ref::cast) can check for at run time.
///
/// # Safety
/// `matches` may return `true` only if [`BamlType::Ref`] can decode the value.
#[diagnostic::on_unimplemented(
    message = "`cast` cannot check for `{Self}`",
    note = "a list, map or tuple does not say cheaply what is in it. Cast to `Array<Any>` or \
            `Map<Str, Any>`, and then cast each item"
)]
pub unsafe trait Cast: BamlType {
    /// # Safety
    /// `raw` must be a live value, and the collector must not run.
    unsafe fn matches(raw: RawVal) -> bool;
}

/// A Rust value that can be made from a BAML value.
///
/// # Safety
/// The result must not refer to the heap for longer than `C` allows.
pub unsafe trait Decode<C: Copy>: Sized {
    /// # Safety
    /// `raw` must be a live value of the type this stands for.
    unsafe fn decode(cx: C, raw: RawVal) -> Self;
}

/// A Rust value that can become a BAML value of type `T`.
///
/// # Safety
/// `encode` must return a value that fits `T`.
#[diagnostic::on_unimplemented(message = "`{Self}` is not a value for `{T}` in BAML")]
pub unsafe trait IntoBaml<T>: Sized {
    /// Moves each [`Ref`] inside into the worker's root stack. Comes before
    /// `encode` for values that may contain one, and never runs the collector.
    ///
    /// # Safety
    /// The caller must release the roots, and only after `encode`.
    unsafe fn pin(&mut self, _roots: Roots) {}

    /// Makes the BAML value. This may run the collector, and may leave roots on
    /// the worker's stack.
    ///
    /// # Safety
    /// `roots` must be the table that the handles inside belong to, and
    /// `expected` must come from a type that `T` stands for.
    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal;
}

/// An owned Rust value that can be copied out of a BAML value of type `T`.
///
/// # Safety
/// `read` must accept every value that `T` allows, or panic.
pub unsafe trait ReadOwned<T>: Sized {
    /// `depth` counts down, so a value that contains itself ends in a panic.
    ///
    /// # Safety
    /// `raw` must be a live value, and the collector must not run.
    unsafe fn read(raw: RawVal, depth: Depth) -> Self;
}

/// How many more levels [`ReadOwned`] may go down.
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

/// A BAML class that the generated crate describes.
///
/// # Safety
/// `Fields<'a>` must be `#[repr(transparent)]` over `Ref<'a, Self>`, and
/// `FieldsMut<'b, 's>` over `RefMut<'b, 's, Self>`.
pub unsafe trait Class: BamlType {
    type Fields<'a>;
    type FieldsMut<'b, 's: 'b>;

    /// The runtime's object for this class.
    fn class() -> *const u8;
}

/// The struct behind a `rust class`. Safe to implement, because each object
/// also knows which struct is in it, and that is checked.
pub trait RustClass: Send + Sync + 'static {
    fn class() -> RustClassObject;
}

/// The runtime's object for a `rust class`.
#[derive(Clone, Copy)]
pub struct RustClassObject(*const u8);

impl RustClassObject {
    /// # Safety
    /// `class` must be such an object.
    #[must_use]
    pub unsafe fn new(class: *const u8) -> Self {
        Self(class)
    }
}

/// Decodes for code that reads in place until `'a` ends.
#[derive(Clone, Copy)]
pub struct Reading<'a>(PhantomData<&'a ()>);

/// Decodes for code that has a [`Baml`], and keeps objects in its root table.
#[derive(Clone, Copy)]
pub struct Holding<'s> {
    roots: Roots,
    _scope: PhantomData<&'s ()>,
}

/// The table of roots that handles refer to: the worker's root stack, or that
/// of an async operation, which stays the same when a task changes threads.
#[derive(Clone, Copy)]
pub struct Roots {
    ctx: *mut BamlCtx,
    /// Null for the worker's root stack.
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

    /// Begins a scope, which [`end_scope`](Self::end_scope) ends when it is
    /// given the number that this returns.
    unsafe fn begin_scope(self) -> usize {
        if self.op.is_null() {
            unsafe { ffi::baml_native_rt_root_mark(self.ctx) }
        } else {
            unsafe { ffi::baml_native_rt_async_scope_begin(self.op) as usize }
        }
    }

    /// Releases every entry that was added in the scope.
    unsafe fn end_scope(self, scope: usize) {
        if self.op.is_null() {
            unsafe { ffi::baml_native_rt_pop_roots_to(self.ctx, scope) };
        } else {
            let outer = u32::try_from(scope).expect("it came from `begin_scope`");
            unsafe { ffi::baml_native_rt_async_scope_end(self.op, outer) };
        }
    }

    /// Runs `f` with the index of `slot` on the worker's root stack, which is
    /// what the runtime's functions take. Releases what `f` leaves there.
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

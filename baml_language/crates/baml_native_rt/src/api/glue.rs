//! What the generated `extern "C"` functions call. Not for users.

use std::{ffi::c_void, future::Future, marker::PhantomData};

use super::{AsyncBaml, Baml, BamlType, CallError, Names, Part};
pub use super::{
    Cast, Class, Decode, Depth, Expected, Holding, IntoBaml, ReadOwned, Reading, Roots, RustClass,
    errors::Thrown, values::Params,
};
pub use crate::__glue::{
    RawVal, RootMarkGuard, alloc_enum_by_ptr, catch_async_start, catch_bare_scalar, catch_sync,
    enum_discriminant, get_root_raw, instance_get_field, is_enum_of, is_instance_of_class,
    push_root_raw, type_class, type_compound, type_enum, verify_abi_link, write_out,
};
use crate::{
    __glue::{
        __AsyncIntoThrownRawVal, __AsyncToRawVal, __IntoThrownRawVal, spawn_gc_async,
        write_raw_result,
    },
    BamlCtx,
};

/// Decodes argument `index` for a function without `baml`.
///
/// # Safety
/// `argv[index]` must fit `T`, and the collector must not run during `'a`.
pub unsafe fn read_arg<'a, T: Decode<Reading<'a>>>(argv: *const RawVal, index: usize) -> T {
    unsafe { T::decode(Reading(PhantomData), crate::__glue::arg(argv, index)) }
}

/// Decodes argument `index` for a function with `baml`.
///
/// # Safety
/// `argv[index]` must fit `T`, and nothing may have run the collector yet.
pub unsafe fn hold_arg<'s, T: Decode<Holding<'s>>>(
    cx: Holding<'s>,
    argv: *const RawVal,
    index: usize,
) -> T {
    unsafe { T::decode(cx, crate::__glue::arg(argv, index)) }
}

/// Runs `f` with a [`Baml`] on the worker's root stack.
///
/// # Safety
/// `ctx` must be the running worker, inside [`catch_sync`].
pub unsafe fn with_baml<R>(
    ctx: *mut BamlCtx,
    f: impl for<'s> FnOnce(&mut Baml<'s>, Holding<'s>) -> R,
) -> R {
    let roots = worker_roots(ctx);
    f(&mut unsafe { Baml::new(roots) }, roots.holding())
}

const fn worker_roots(ctx: *mut BamlCtx) -> Roots {
    Roots {
        ctx,
        op: std::ptr::null_mut(),
    }
}

/// The type that a function returns in this call, which the compiled caller
/// passes as the last argument.
#[derive(Clone, Copy)]
pub struct ReturnType(Place);

#[derive(Clone, Copy)]
enum Place {
    Read(RawVal),
    Held(u32),
}

impl ReturnType {
    /// For a function without `baml`.
    ///
    /// # Safety
    /// `argv[index]` must be a type, and the collector must not run until it
    /// is used.
    #[must_use]
    pub unsafe fn read(argv: *const RawVal, index: usize) -> Self {
        Self(Place::Read(unsafe { crate::__glue::arg(argv, index) }))
    }

    /// For a function with `baml`.
    ///
    /// # Safety
    /// `argv[index]` must be a type, and nothing may have run the collector yet.
    #[must_use]
    pub unsafe fn hold(cx: Holding<'_>, argv: *const RawVal, index: usize) -> Self {
        Self(Place::Held(unsafe {
            cx.roots.hold(crate::__glue::arg(argv, index))
        }))
    }
}

/// Encodes what a Rust function returned. Runs the collector only after every
/// `Ref` in `value` is rooted.
unsafe fn finish<T>(roots: Roots, ty: ReturnType, mut value: impl IntoBaml<T>) -> RawVal {
    unsafe {
        let _guard = RootMarkGuard::enter(roots.ctx);
        value.pin(roots);
        let ty = match ty.0 {
            Place::Read(ty) => ty,
            Place::Held(slot) => roots.get(slot),
        };
        value.encode(roots, Expected::new(roots, ty))
    }
}

/// Writes the result of a function that does not throw.
///
/// # Safety
/// `ctx` must be the running worker, `ty` the type that this call returns, and
/// `out` valid for a write.
pub unsafe fn write<T>(
    ctx: *mut BamlCtx,
    out: *mut RawVal,
    ty: ReturnType,
    value: impl IntoBaml<T>,
) {
    unsafe {
        write_out(out, finish(worker_roots(ctx), ty, value));
    }
}

/// Writes the result of a function that can throw.
///
/// # Safety
/// As for [`write`].
pub unsafe fn write_result<T, E: Thrown>(
    ctx: *mut BamlCtx,
    out: *mut RawVal,
    ty: ReturnType,
    result: Result<impl IntoBaml<T>, impl Into<CallError<E>>>,
) {
    let result = result.map_err(|error| Raise(error.into()));
    unsafe {
        write_raw_result(ctx, out, result, |ctx, value| {
            finish(worker_roots(ctx), ty, value)
        });
    }
}

/// Starts an async function. `build` gets its `baml`, decodes the arguments
/// and returns the future. Argument `return_type` is as for [`ReturnType`].
///
/// # Safety
/// `ctx` must be the running worker, and `build` must not run the collector.
pub unsafe fn start_async<T, R, E, X, F>(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    return_type: usize,
    build: impl FnOnce(AsyncBaml<'static>, Holding<'static>) -> F,
) -> *mut c_void
where
    T: 'static,
    R: IntoBaml<T>,
    E: Thrown,
    X: Into<CallError<E>>,
    F: Future<Output = Result<R, X>> + Send + 'static,
{
    unsafe {
        spawn_gc_async(ctx, |cx| {
            let roots = Roots {
                ctx,
                op: cx.op_ptr as *mut c_void,
            };
            // Only the number, because `RawVal` is not `Send`.
            let ty = roots.hold(crate::__glue::arg(argv, return_type));
            let future = build(AsyncBaml::new(cx.op_ptr), roots.holding());
            async move {
                match future.await {
                    Ok(value) => Ok(Return::<R, T>(value, ty, PhantomData)),
                    Err(error) => Err(Raise(error.into())),
                }
            }
        })
    }
}

/// What an async function returned, as a value for `T`, and the entry that
/// holds the exact type.
struct Return<R, T>(R, u32, Names<T>);

unsafe impl<T, R: IntoBaml<T>> __AsyncToRawVal for Return<R, T> {
    unsafe fn async_to_raw(self, ctx: *mut BamlCtx, op: *mut c_void) -> RawVal {
        unsafe { finish(Roots { ctx, op }, ReturnType(Place::Held(self.1)), self.0) }
    }
}

/// What a function raised.
struct Raise<E>(CallError<E>);

impl<E: Thrown> Raise<E> {
    /// The value, and whether it is a panic.
    unsafe fn encode(self, roots: Roots) -> (RawVal, bool) {
        match self.0 {
            CallError::Error(error) => (unsafe { error.encode(roots) }, false),
            CallError::Panic(panic) => (unsafe { panic.encode(roots) }, true),
        }
    }
}

unsafe impl<E: Thrown> __IntoThrownRawVal for Raise<E> {
    unsafe fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        unsafe { self.encode(worker_roots(ctx)) }
    }
}

unsafe impl<E: Thrown> __AsyncIntoThrownRawVal for Raise<E> {
    unsafe fn async_into_thrown_raw(self, ctx: *mut BamlCtx, op: *mut c_void) -> (RawVal, bool) {
        unsafe { self.encode(Roots { ctx, op }) }
    }
}

/// Collects the fields of a new object. Each stays rooted while the next one
/// is created.
pub struct Fields<const N: usize> {
    roots: Roots,
    class: *const u8,
    slots: [usize; N],
    len: usize,
    _guard: RootMarkGuard,
}

impl<const N: usize> Fields<N> {
    /// # Safety
    /// `roots.ctx` must be the running worker, no `Ref` may be alive, and
    /// `class` must be a class that is not generic.
    #[must_use]
    pub unsafe fn new(roots: Roots, class: *const u8) -> Self {
        Self {
            roots,
            class,
            slots: [0; N],
            len: 0,
            _guard: unsafe { RootMarkGuard::enter(roots.ctx) },
        }
    }

    /// Adds the next field.
    ///
    /// # Safety
    /// The type of the field must be `T`.
    #[must_use]
    pub unsafe fn field<T: BamlType>(mut self, value: impl IntoBaml<T>) -> Self {
        let roots = self.roots;
        unsafe {
            let expected = if T::EXACT {
                Expected::UNKNOWN
            } else {
                let class = crate::__glue::type_class(roots.ctx, self.class);
                Expected::new(roots, class).part::<T>(roots, Part::Field, self.len)
            };
            let value = value.encode(roots, expected);
            self.slots[self.len] = push_root_raw(roots.ctx, value);
        }
        self.len += 1;
        self
    }

    #[must_use]
    pub fn finish(self) -> RawVal {
        assert_eq!(self.len, N, "a BAML object needs a value for each field");
        let ctx = self.roots.ctx;
        // SAFETY: By the contracts of `new` and `field`.
        unsafe {
            let fields = self.slots.map(|slot| get_root_raw(ctx, slot));
            crate::__glue::alloc_instance_by_class(ctx, self.class, &fields)
        }
    }
}

/// Creates an object for a generated `Class::new`.
///
/// # Safety
/// `create` must return a `T`.
pub unsafe fn new_object<'s, T: BamlType>(
    baml: &mut Baml<'s>,
    create: impl FnOnce(Roots) -> RawVal,
) -> super::Handle<'s, T> {
    unsafe { baml.hold_new(create) }
}

//! What the generated `extern "C"` functions call. Not for users.

use std::{ffi::c_void, future::Future, marker::PhantomData};

use super::{AsyncBaml, Baml, BamlStr, BamlType, CallError, Names, Part, Str};
pub use super::{
    Cast, Class, Decode, Depth, Expected, Holding, IntoBaml, ReadOwned, Reading, Roots, RustClass,
    RustClassObject,
    errors::Thrown,
    values::{OwnRustObject, Params, is_list, is_map, is_string, is_tuple},
};
pub use crate::{
    __baml_class as class, __baml_enum as baml_enum, __baml_message_class as message_class,
    __baml_owned_class as owned_class, __baml_symbol as symbol, __baml_throws as throws,
    __baml_throws_error as throws_error, __baml_union as union, __baml_union_cast as union_cast,
    __glue::{
        NativeGuard, RawVal, RootMarkGuard, alloc_enum_by_ptr, enum_discriminant, get_root_raw,
        instance_get_field, is_enum_of, is_instance_of_class, push_root_raw, type_class,
        type_compound, type_enum, verify_abi_link, write_out,
    },
    BamlCtx,
};
use crate::{
    __glue::{
        __AsyncIntoThrownRawVal, __AsyncToRawVal, __IntoThrownRawVal, spawn_gc_async,
        write_raw_result,
    },
    ffi,
};

/// Runs `f` on the stack of the worker's thread. BAML tasks have small stacks
/// without a guard page, so Rust code that needs more would overwrite the memory
/// of another task.
unsafe fn on_thread_stack<R>(ctx: *mut BamlCtx, f: impl FnOnce() -> R) -> R {
    struct Call<F, R> {
        f: Option<F>,
        result: Option<R>,
    }
    unsafe extern "C" fn run<F: FnOnce() -> R, R>(call: *mut c_void) {
        let call = unsafe { &mut *call.cast::<Call<F, R>>() };
        call.result = call.f.take().map(|f| f());
    }
    fn entry<F: FnOnce() -> R, R>(_: &Call<F, R>) -> unsafe extern "C" fn(*mut c_void) {
        run::<F, R>
    }

    let mut call = Call {
        f: Some(f),
        result: None,
    };
    let run = entry(&call);
    unsafe { ffi::baml_native_rt_on_thread_stack(ctx, run, (&raw mut call).cast()) };
    call.result.expect("the call ran")
}

/// # Safety
/// As for [`crate::__glue::catch_sync`], and compiled BAML called this.
pub unsafe fn catch_sync(ctx: *mut BamlCtx, out: *mut RawVal, f: impl FnOnce()) {
    unsafe { on_thread_stack(ctx, || crate::__glue::catch_sync(ctx, out, f)) }
}

/// # Safety
/// As for [`crate::__glue::catch_bare_scalar`], and compiled BAML called this.
pub unsafe fn catch_bare_scalar<R: Default>(ctx: *mut BamlCtx, f: impl FnOnce() -> R) -> R {
    unsafe { on_thread_stack(ctx, || crate::__glue::catch_bare_scalar(ctx, f)) }
}

/// # Safety
/// As for [`crate::__glue::catch_async_start`], and compiled BAML called this.
pub unsafe fn catch_async_start(ctx: *mut BamlCtx, f: impl FnOnce() -> *mut c_void) -> *mut c_void {
    unsafe { on_thread_stack(ctx, || crate::__glue::catch_async_start(ctx, f)) }
}

/// A BAML type with one value, such as `"low"`.
#[derive(Clone, Copy)]
pub enum Literal {
    Str(&'static str),
    Int(i64),
    Bool(bool),
}

impl Literal {
    /// # Safety
    /// `raw` must be a live value.
    #[must_use]
    pub unsafe fn matches(self, raw: RawVal) -> bool {
        match self {
            Self::Str(text) => is_string(raw) && unsafe { crate::__glue::borrow_str(raw) } == text,
            Self::Int(value) => raw.as_int() == Some(value),
            Self::Bool(value) => raw.as_boolean() == Some(value),
        }
    }

    /// # Safety
    /// As for [`IntoBaml::encode`].
    #[must_use]
    pub unsafe fn encode(self, roots: Roots) -> RawVal {
        let expected = Expected::UNKNOWN;
        unsafe {
            match self {
                Self::Str(text) => IntoBaml::<Str>::encode(BamlStr::from(text), roots, expected),
                Self::Int(value) => value.encode(roots, expected),
                Self::Bool(value) => value.encode(roots, expected),
            }
        }
    }

    /// # Safety
    /// As for [`BamlType::type_object`].
    #[must_use]
    pub unsafe fn type_object(self, ctx: *mut BamlCtx) -> RawVal {
        let roots = worker_roots(ctx);
        let mut raw = RawVal::NULL;
        unsafe {
            let _guard = RootMarkGuard::enter(ctx);
            let value = push_root_raw(ctx, self.encode(roots));
            ffi::baml_native_rt_type_literal(ctx, value, &raw mut raw);
        }
        raw
    }
}

/// The object for a union of the types that `members` give.
///
/// # Safety
/// As for [`BamlType::type_object`].
pub unsafe fn type_union(
    ctx: *mut BamlCtx,
    members: &[unsafe fn(*mut BamlCtx) -> RawVal],
) -> RawVal {
    const UNION: u8 = 4;
    unsafe {
        let _guard = RootMarkGuard::enter(ctx);
        let slots: Vec<usize> = members
            .iter()
            .map(|member| push_root_raw(ctx, member(ctx)))
            .collect();
        let types: Vec<RawVal> = slots
            .into_iter()
            .map(|slot| get_root_raw(ctx, slot))
            .collect();
        type_compound(ctx, UNION, &types)
    }
}

/// Ends the decoding of a union whose value is none of its members.
pub fn no_variant(name: &str) -> ! {
    panic!("BAML gave Rust a value that `{name}` has no variant for")
}

/// Ends a Rust function that is not written yet, with the panic
/// `baml.panics.Todo`. Not a Rust panic, so it prints nothing.
pub fn todo(name: &str) -> ! {
    std::panic::resume_unwind(Box::new(crate::__glue::NotWritten(name.to_owned())))
}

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

/// Runs `f` while the collector may run on other threads. For a function whose
/// arguments are not in BAML's memory, so that it can be slow.
///
/// # Safety
/// `ctx` must be the running worker, and nothing that `f` can reach may point
/// into BAML's memory.
pub unsafe fn while_collector_runs<R>(ctx: *mut BamlCtx, f: impl FnOnce() -> R) -> R {
    let _guard = unsafe { NativeGuard::enter(ctx) };
    f()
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
/// As for [`write()`].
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
            CallError::Error(error) => (unsafe { error.throw(roots) }, false),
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

//! Handles the library issues, and the function values BAML returns.
//!
//! A [`Handle`] owns one library handle (a function value, a future, or an
//! instance of an opaque class) and releases it (`baml_lib_release`) when
//! its last clone is dropped. A call pins every handle it sends: the writer
//! keeps a clone until the call ends, because the library reads an async
//! call's arguments after `baml_lib_call` has returned.
//!
//! A [`BamlFunction`] is a function value BAML returned, called with
//! [`call`](BamlFunction::call) or [`call_sync`](BamlFunction::call_sync)
//! (target kind 1: a count, then the arguments self-describing; the result
//! self-describing), and sent back to BAML as itself.

#![allow(unsafe_code)]

use std::{marker::PhantomData, sync::Arc};

use super::{
    DecodeError, Error, Reader, Writer,
    codec::{BamlType, EncodeDynamic, FromDynamic},
    library::Linked,
    realized_ty::{FunctionParamTy, RealizedTy},
};

pub(crate) type ReleaseFn = unsafe extern "C" fn(u64) -> i32;

/// One reference to an object the library holds. While the host holds a
/// reference to an object, every crossing of it carries the same id, and
/// the library counts one per crossing the host read: each `Handle` read is
/// one of those counts, given back once (`baml_lib_release`) when its last
/// clone is dropped. Two handles are equal exactly when they come from the
/// same load of the library and carry the same id (one object), and they
/// hash by the id.
#[derive(Clone)]
pub struct Handle(Arc<HandleInner>);

struct HandleInner {
    id: u64,
    /// The load of the library the id belongs to ([`Linked::load_id`]).
    load: usize,
    release: Option<ReleaseFn>,
}

impl Drop for HandleInner {
    fn drop(&mut self) {
        // Counted here, where the last clone goes, exactly once.
        live_handles(-1);
        if let Some(release) = self.release {
            // SAFETY: plain call; an unknown or released handle, or a
            // library that shut down, only returns an error code.
            unsafe {
                release(self.id);
            }
        }
    }
}

impl Handle {
    pub(crate) fn new(id: u64, load: usize, release: Option<ReleaseFn>) -> Self {
        live_handles(1);
        Self(Arc::new(HandleInner { id, load, release }))
    }

    /// The library's number for it.
    pub fn id(&self) -> u64 {
        self.0.id
    }
}

static LIVE_HANDLES: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

fn live_handles(delta: i64) {
    LIVE_HANDLES.fetch_add(delta, std::sync::atomic::Ordering::Relaxed);
}

/// How many handles this process holds (every clone of one counts once).
#[doc(hidden)]
pub(crate) fn live_handle_count() -> i64 {
    LIVE_HANDLES.load(std::sync::atomic::Ordering::Relaxed)
}

impl PartialEq for Handle {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id && self.0.load == other.0.load
    }
}

impl Eq for Handle {}

impl std::hash::Hash for Handle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.0.id, state);
    }
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Handle({})", self.0.id)
    }
}

/// Per-call options of a call through a function value (`timeout_ms`).
/// Generated code converts the SDK's `BamlOptions` into it.
#[derive(Debug, Clone, Default)]
pub struct CallOptions {
    timeout_ms: Option<u32>,
    /// `baml.spawn.CancelToken` handles: the call is cancelled when any of
    /// them fires (sent in the call's options block).
    cancel: Vec<Handle>,
}

/// A value that is a `baml.spawn.CancelToken` (the generated type).
#[doc(hidden)]
pub trait CancelHandle {
    fn cancel_handle(&self) -> &Handle;
}

impl CallOptions {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn timeout_ms(mut self, timeout: u32) -> Self {
        self.timeout_ms = Some(timeout);
        self
    }

    /// Cancels the call when `token` fires (one more token each time).
    #[must_use]
    pub fn cancel(mut self, token: &impl CancelHandle) -> Self {
        self.cancel.push(token.cancel_handle().clone());
        self
    }

    #[doc(hidden)]
    pub fn timeout_ms_value(&self) -> Option<u32> {
        self.timeout_ms
    }

    #[doc(hidden)]
    pub fn cancel_handles(&self) -> &[Handle] {
        &self.cancel
    }
}

impl From<&CallOptions> for CallOptions {
    fn from(value: &CallOptions) -> Self {
        value.clone()
    }
}

/// The arguments of a call through a function value: a tuple of values,
/// each sent self-describing.
pub trait FunctionArgs {
    const ARITY: usize;
    #[doc(hidden)]
    fn encode_args(&self, w: &mut Writer<'_>);
}

impl FunctionArgs for () {
    const ARITY: usize = 0;
    fn encode_args(&self, _w: &mut Writer<'_>) {}
}

macro_rules! function_args {
    ($n:expr; $($t:ident $i:tt),+) => {
        impl<$($t: EncodeDynamic),+> FunctionArgs for ($($t,)+) {
            const ARITY: usize = $n;
            fn encode_args(&self, w: &mut Writer<'_>) {
                $(self.$i.encode_dynamic(w);)+
            }
        }
    };
}

function_args!(1; A 0);
function_args!(2; A 0, B 1);
function_args!(3; A 0, B 1, C 2);
function_args!(4; A 0, B 1, C 2, D 3);
function_args!(5; A 0, B 1, C 2, D 3, E 4);
function_args!(6; A 0, B 1, C 2, D 3, E 4, F 5);
function_args!(7; A 0, B 1, C 2, D 3, E 4, F 5, G 6);
function_args!(8; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);

/// Type-level parameter list for [`BamlFunction`] (`BamlType` / `RealizedTy`).
#[doc(hidden)]
pub trait FunctionArgTypes {
    fn baml_arg_types() -> Vec<serde_json::Value>;
    fn realized_arg_tys(linked: &Linked) -> Vec<FunctionParamTy>;
}

impl FunctionArgTypes for () {
    fn baml_arg_types() -> Vec<serde_json::Value> {
        Vec::new()
    }
    fn realized_arg_tys(_linked: &Linked) -> Vec<FunctionParamTy> {
        Vec::new()
    }
}

macro_rules! impl_function_arg_types {
    (@step [$($acc:ident),*]) => {};
    (@step [$($acc:ident),*] $head:ident $(, $rest:ident)*) => {
        impl<$($acc: BamlType,)* $head: BamlType> FunctionArgTypes for ($($acc,)* $head,) {
            fn baml_arg_types() -> Vec<serde_json::Value> {
                vec![$($acc::baml_type(),)* $head::baml_type()]
            }
            fn realized_arg_tys(linked: &Linked) -> Vec<FunctionParamTy> {
                vec![
                    $(FunctionParamTy::required(None, $acc::realized_ty(linked)),)*
                    FunctionParamTy::required(None, $head::realized_ty(linked)),
                ]
            }
        }
        impl_function_arg_types!(@step [$($acc,)* $head] $($rest),*);
    };
    ($($t:ident),+ $(,)?) => {
        impl_function_arg_types!(@step [] $($t),+);
    };
}

impl_function_arg_types!(
    A0, A1, A2, A3, A4, A5, A6, A7, A8, A9, A10, A11, A12, A13, A14, A15
);

/// A function value: one BAML returned (its handle), or one the host made
/// from its own closure ([`BamlFunction::host`]) to put inside a value it
/// sends, such as a class's function-typed field. Rust cannot implement
/// the `Fn` traits for it on stable Rust, so one from BAML is called with
/// [`call`](Self::call) (async) or [`call_sync`](Self::call_sync).
/// Dropping the last clone of one from BAML releases it.
pub struct BamlFunction<Args, Ret, Throws> {
    target: Target,
    marker: PhantomData<fn(Args) -> Result<Ret, Throws>>,
}

#[derive(Clone)]
enum Target {
    /// A function value the library issued.
    Value { handle: Handle, linked: Arc<Linked> },
    /// The host's own closure: registered as a host function each time it
    /// is sent (kind 1 and its id).
    Host(Arc<HostCall>),
}

type HostCall =
    dyn Fn(&mut Reader<'_>, &Arc<Linked>) -> Result<super::host::HostFuture, String> + Send + Sync;

impl<Args, Ret, Throws> Clone for BamlFunction<Args, Ret, Throws> {
    fn clone(&self) -> Self {
        Self {
            target: self.target.clone(),
            marker: PhantomData,
        }
    }
}

impl<Args, Ret, Throws> std::fmt::Debug for BamlFunction<Args, Ret, Throws> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.target {
            Target::Value { handle, .. } => f
                .debug_struct("BamlFunction")
                .field("handle", handle)
                .finish_non_exhaustive(),
            Target::Host(_) => f.write_str("BamlFunction(host closure)"),
        }
    }
}

/// Two function values are equal exactly when they are one function value
/// on the BAML side (one handle id from one load), or clones of one host
/// closure; they hash by it.
impl<Args, Ret, Throws> PartialEq for BamlFunction<Args, Ret, Throws> {
    fn eq(&self, other: &Self) -> bool {
        match (&self.target, &other.target) {
            (Target::Value { handle: a, .. }, Target::Value { handle: b, .. }) => a == b,
            (Target::Host(a), Target::Host(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl<Args, Ret, Throws> Eq for BamlFunction<Args, Ret, Throws> {}

impl<Args, Ret, Throws> std::hash::Hash for BamlFunction<Args, Ret, Throws> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match &self.target {
            Target::Value { handle, .. } => std::hash::Hash::hash(handle, state),
            Target::Host(call) => std::ptr::hash(Arc::as_ptr(call).cast::<u8>(), state),
        }
    }
}

impl<Args, Ret, Throws> BamlFunction<Args, Ret, Throws> {
    /// A function value made from the host's own closure, for a
    /// function-typed field (or list item, optional, ...) of a value the
    /// host sends: BAML calls the closure, as for a whole parameter of that
    /// function type. The closure takes the function type's parameters in
    /// order and returns its result (a `Result` with its error type to
    /// throw).
    pub fn host<M, C>(callback: C) -> Self
    where
        C: super::host::HostCallback<Args, Ret, M, Throws = Throws>,
    {
        let erased: Box<HostCall> = callback.erase();
        Self {
            target: Target::Host(Arc::from(erased)),
            marker: PhantomData,
        }
    }

    pub(crate) fn from_library_parts(handle: Handle, linked: Arc<Linked>) -> Self {
        Self {
            target: Target::Value { handle, linked },
            marker: PhantomData,
        }
    }

    /// A function value in a result: its flat `REF_HANDLE` slot (library → host).
    #[doc(hidden)]
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError>
    where
        Self: BamlType,
    {
        let handle = super::handles::read_typed_ref_handle::<Self>(
            r,
            super::handles::handle_kind::FUNCTION,
        )?;
        Ok(Self::from_library_parts(
            handle.into_handle(),
            r.linked_arc(),
        ))
    }

    /// Sends it, wherever its function type is declared: a function value
    /// from BAML as kind 0 and its handle; a host closure registered as a
    /// host function, kind 1 and its id.
    #[doc(hidden)]
    pub fn encode(&self, w: &mut Writer<'_>) {
        match &self.target {
            Target::Value { handle, .. } => {
                w.slot_handle(handle);
            }
            Target::Host(call) => {
                let call = Arc::clone(call);
                let owner = w.generation();
                let id = super::host::register(
                    Box::new(move |r, linked| call(r, linked)),
                    w.linked_arc(),
                    owner,
                );
                w.sent.host_fns.push(id);
                w.u8(super::tag::HOST_FN);
                w.u64(id);
            }
        }
    }

    /// Its handle; `None` for a host closure.
    pub fn handle(&self) -> Option<&Handle> {
        match &self.target {
            Target::Value { handle, .. } => Some(handle),
            Target::Host(_) => None,
        }
    }

    pub(crate) fn library_target_parts(&self) -> Result<(&Handle, &Arc<Linked>), Error<Throws>> {
        match &self.target {
            Target::Value { handle, linked } => Ok((handle, linked)),
            Target::Host(_) => Err(Error::Sdk(super::SdkError::new(
                "this function value is the host's own closure: call the closure itself",
            ))),
        }
    }
}

impl<Args: FunctionArgTypes, Ret: BamlType, Throws: BamlType> BamlType
    for BamlFunction<Args, Ret, Throws>
{
    fn baml_type() -> serde_json::Value {
        serde_json::json!({
            "kind": "function",
            "params": Args::baml_arg_types(),
            "returns": Ret::baml_type(),
            "throws": Throws::baml_type(),
        })
    }

    fn realized_ty(linked: &Linked) -> RealizedTy {
        RealizedTy::Function {
            params: Args::realized_arg_tys(linked).into_boxed_slice(),
            ret: Box::new(Ret::realized_ty(linked)),
            throws: Box::new(Throws::realized_ty(linked)),
        }
    }
}

impl<Args, Ret, Throws> EncodeDynamic for BamlFunction<Args, Ret, Throws> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        self.encode(w);
    }
}

impl<Args, Ret, Throws> FromDynamic for BamlFunction<Args, Ret, Throws>
where
    Self: BamlType,
{
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(super::handles::try_read_typed_ref_handle::<Self>(
            r,
            super::handles::handle_kind::FUNCTION,
        )?
        .map(|h| Self::from_library_parts(h.into_handle(), r.linked_arc())))
    }

    fn from_resolved_handle(
        linked: Arc<Linked>,
        handle: Handle,
        _kind: u8,
        _rtid: u32,
        actual: Arc<RealizedTy>,
    ) -> Result<Self, DecodeError> {
        linked.check_realized_ty_ok(&actual)?;
        Ok(Self::from_library_parts(handle, linked))
    }
}

impl<Args, Ret, Throws> BamlFunction<Args, Ret, Throws>
where
    Args: FunctionArgs,
    Ret: FromDynamic,
    Throws: FromDynamic,
{
    fn library_target(&self) -> Result<(&Handle, &Arc<Linked>), Error<Throws>> {
        match &self.target {
            Target::Value { handle, linked } => Ok((handle, linked)),
            Target::Host(_) => Err(Error::Sdk(super::SdkError::new(
                "this function value is the host's own closure: call the closure itself",
            ))),
        }
    }

    /// Calls it. Like generated functions, the plain name is async;
    /// [`call_sync`](Self::call_sync) blocks.
    pub async fn call(&self, args: Args) -> Result<Ret, Error<Throws>> {
        self.call_with_options(args, CallOptions::default()).await
    }

    /// [`call`](Self::call) with per-call options.
    pub async fn call_with_options(
        &self,
        args: Args,
        options: impl Into<CallOptions>,
    ) -> Result<Ret, Error<Throws>> {
        let (handle, linked) = self.library_target()?;
        super::library::call_target(
            Arc::clone(linked),
            super::library::TARGET_CALLABLE,
            handle.id(),
            Some(handle.clone()),
            options.into(),
            |w| {
                write_args(w, &args);
                Ok(())
            },
            read_result::<Ret>,
            Throws::from_dynamic,
        )
        .await
    }

    /// Calls it, blocking until it returns.
    pub fn call_sync(&self, args: Args) -> Result<Ret, Error<Throws>> {
        self.call_sync_with_options(args, CallOptions::default())
    }

    /// [`call_sync`](Self::call_sync) with per-call options.
    #[allow(clippy::needless_pass_by_value)]
    pub fn call_sync_with_options(
        &self,
        args: Args,
        options: impl Into<CallOptions>,
    ) -> Result<Ret, Error<Throws>> {
        let (handle, linked) = self.library_target()?;
        super::library::call_target_sync(
            linked,
            super::library::TARGET_CALLABLE,
            handle.id(),
            Some(handle.clone()),
            options.into(),
            |w| {
                write_args(w, &args);
                Ok(())
            },
            read_result::<Ret>,
            Throws::from_dynamic,
        )
    }
}

fn write_args<Args: FunctionArgs>(w: &mut Writer<'_>, args: &Args) {
    w.count(Args::ARITY);
    args.encode_args(w);
}

fn read_result<Ret: FromDynamic>(r: &mut Reader<'_>) -> Result<Ret, DecodeError> {
    Ret::from_dynamic(r)?.ok_or(DecodeError::WrongType {
        expected: std::any::type_name::<Ret>(),
        got: "a value of another type",
    })
}

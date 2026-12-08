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

use crate::{
    DecodeError, Error, Reader, Writer,
    codec::{EncodeDynamic, FromDynamic},
    library::Linked,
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

/// A function value BAML returned. Rust cannot implement the `Fn` traits
/// for it on stable Rust, so it is called with [`call`](Self::call) (async)
/// or [`call_sync`](Self::call_sync). Dropping the last clone releases it.
pub struct BamlFunction<Args, Ret, Throws> {
    handle: Handle,
    linked: Arc<Linked>,
    marker: PhantomData<fn(Args) -> Result<Ret, Throws>>,
}

impl<Args, Ret, Throws> Clone for BamlFunction<Args, Ret, Throws> {
    fn clone(&self) -> Self {
        Self {
            handle: self.handle.clone(),
            linked: Arc::clone(&self.linked),
            marker: PhantomData,
        }
    }
}

impl<Args, Ret, Throws> std::fmt::Debug for BamlFunction<Args, Ret, Throws> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BamlFunction")
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

/// Two function values are equal exactly when they are one function value
/// on the BAML side (one handle id from one load), and they hash by it.
impl<Args, Ret, Throws> PartialEq for BamlFunction<Args, Ret, Throws> {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle
    }
}

impl<Args, Ret, Throws> Eq for BamlFunction<Args, Ret, Throws> {}

impl<Args, Ret, Throws> std::hash::Hash for BamlFunction<Args, Ret, Throws> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.handle, state);
    }
}

impl<Args, Ret, Throws> BamlFunction<Args, Ret, Throws> {
    /// A function value in a result: its handle (typed form, library →
    /// host).
    #[doc(hidden)]
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            handle: r.handle()?,
            linked: r.linked_arc(),
            marker: PhantomData,
        })
    }

    /// Sends it back as a whole parameter of its function type: kind 0,
    /// then its handle.
    #[doc(hidden)]
    pub fn encode(&self, w: &mut Writer<'_>) {
        w.u8(0);
        w.handle(&self.handle);
    }

    /// Its handle.
    pub fn handle(&self) -> &Handle {
        &self.handle
    }
}

/// Inside a self-describing value (a list a callback receives): tag 12 and
/// its handle, as the library writes a function value there.
impl<Args, Ret, Throws> EncodeDynamic for BamlFunction<Args, Ret, Throws> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.u8(crate::tag::HANDLE);
        w.handle(&self.handle);
    }
}

impl<Args, Ret, Throws> FromDynamic for BamlFunction<Args, Ret, Throws> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        if r.u8()? != crate::tag::HANDLE {
            return Ok(None);
        }
        Ok(Some(Self {
            handle: r.handle()?,
            linked: r.linked_arc(),
            marker: PhantomData,
        }))
    }
}

impl<Args, Ret, Throws> BamlFunction<Args, Ret, Throws>
where
    Args: FunctionArgs,
    Ret: FromDynamic,
    Throws: FromDynamic,
{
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
        crate::library::call_target(
            Arc::clone(&self.linked),
            crate::library::TARGET_CALLABLE,
            self.handle.id(),
            Some(self.handle.clone()),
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
        crate::library::call_target_sync(
            &self.linked,
            crate::library::TARGET_CALLABLE,
            self.handle.id(),
            Some(self.handle.clone()),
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

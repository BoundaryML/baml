//! Host functions (Rust closures BAML calls), host values (Rust values BAML
//! holds), and the reply a host call gets.
//!
//! A closure passed for a function-typed parameter is erased through
//! [`HostCallback`] and registered under a fresh id (never reused); the
//! argument crosses as kind 1 and that id. When BAML calls it, the host call
//! arrives either from `baml_lib_call_sync` / `baml_lib_reply_sync` on the
//! calling thread (a sync call still running), or as an event: the event
//! names the call running the code, and the future of that call runs the
//! closure (so it runs in the caller's task, under the caller's executor); a
//! host call of a call that already returned runs on one thread of this
//! crate's. Every host call gets exactly one reply, whatever fails while it
//! is built. `HOST_FN_DROPPED` forgets the closure.
//!
//! A [`HostValue`] crosses as tag 17 and a token this crate chose (a
//! counter, never reused for another value). The registry counts sends per
//! token: one up per send in bytes the library took, one down per
//! `HOST_VALUE_DROPPED`; at zero the value is let go, but not while a result
//! received before that event may still be decoded (see [`Window`]).

use std::{
    any::Any,
    collections::{BTreeMap, HashMap},
    convert::Infallible,
    future::Future,
    pin::Pin,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

use crate::{
    DecodeError, Reader, Writer,
    codec::{Decode, EncodeDynamic, FromDynamic, Throw},
    error::ThrownValue,
    function::Handle,
    library::Linked,
    tag,
};

/// Reply statuses (`baml_lib.h`).
pub(crate) const REPLY_RETURNED: u32 = 0;
pub(crate) const REPLY_THREW: u32 = 1;
pub(crate) const REPLY_HOST_ERROR: u32 = 2;
pub(crate) const REPLY_PANIC: u32 = 3;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ───────────── what one encoding sent ─────────────

/// What bytes a [`Writer`] wrote hand over to the library: host values
/// (counted per send), host functions (registered for these bytes) and
/// handles (pinned until the call ends).
#[derive(Default)]
pub(crate) struct Sent {
    pub(crate) tokens: Vec<u64>,
    pub(crate) host_fns: Vec<u64>,
    pub(crate) pins: Vec<Handle>,
}

impl Sent {
    /// The library did not take the bytes (refused before reading them, or
    /// they were never sent): give back what was counted or registered.
    pub(crate) fn undo(self) {
        for token in self.tokens {
            host_value_dropped(token);
        }
        if !self.host_fns.is_empty() {
            // The closures are dropped after the lock: their captures are
            // user values.
            let gone: Vec<_> = {
                let mut fns = lock(&HOST_FNS.table);
                self.host_fns
                    .iter()
                    .filter_map(|id| fns.remove(id))
                    .collect()
            };
            drop(gone);
        }
    }
}

// ───────────── decode windows ─────────────

/// While a window is open, no host value whose count reached zero after the
/// window opened is let go: bytes received in the window (a call's result,
/// a host call's arguments) can carry its token. A call opens one before it
/// starts and closes it once its result is decoded; the event reader opens
/// one for each host call it receives.
pub(crate) struct Window(u64);

#[derive(Default)]
struct Windows {
    next: u64,
    open: BTreeMap<u64, usize>,
    /// Values whose count reached zero, with the window number current then.
    graveyard: Vec<(u64, Arc<HostValueInner>)>,
}

static WINDOWS: LazyLock<Mutex<Windows>> = LazyLock::new(Mutex::default);

impl Window {
    pub(crate) fn open() -> Self {
        let mut w = lock(&WINDOWS);
        let id = w.next;
        w.next += 1;
        *w.open.entry(id).or_default() += 1;
        Self(id)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let freed = {
            let mut w = lock(&WINDOWS);
            if let Some(n) = w.open.get_mut(&self.0) {
                *n -= 1;
                if *n == 0 {
                    w.open.remove(&self.0);
                }
            }
            take_free(&mut w)
        };
        drop(freed);
    }
}

/// The graveyard entries no open window can still need.
fn take_free(w: &mut Windows) -> Vec<Arc<HostValueInner>> {
    let oldest = w.open.keys().next().copied().unwrap_or(u64::MAX);
    let mut freed = Vec::new();
    w.graveyard.retain(|(at, inner)| {
        if oldest >= *at {
            freed.push(Arc::clone(inner));
            false
        } else {
            true
        }
    });
    freed
}

// ───────────── host values ─────────────

struct HostValueInner {
    original: Arc<dyn Any + Send + Sync>,
    /// The token this value was last sent under (the registry may have let
    /// it go since).
    token: Mutex<Option<u64>>,
}

struct HostValues {
    next: AtomicU64,
    /// token → (value, sends not yet dropped).
    table: Mutex<HashMap<u64, (Arc<HostValueInner>, u64)>>,
}

static HOST_VALUES: LazyLock<HostValues> = LazyLock::new(|| HostValues {
    next: AtomicU64::new(1),
    table: Mutex::new(HashMap::new()),
});

/// A `HOST_VALUE_DROPPED` (or a send the library never took): one send of
/// `token` fewer. At zero the value waits for the windows open now.
pub(crate) fn host_value_dropped(token: u64) {
    let gone = {
        let mut table = lock(&HOST_VALUES.table);
        match table.get_mut(&token) {
            Some((_, count)) if *count > 1 => {
                *count -= 1;
                None
            }
            Some(_) => table.remove(&token).map(|(inner, _)| inner),
            None => None,
        }
    };
    if let Some(inner) = gone {
        let freed = {
            let mut w = lock(&WINDOWS);
            let at = w.next;
            w.graveyard.push((at, inner));
            take_free(&mut w)
        };
        drop(freed);
    }
}

/// How many tokens the registry holds, and how many values wait for a
/// window to close.
#[doc(hidden)]
pub(crate) fn host_value_counts() -> (usize, usize) {
    let tokens = lock(&HOST_VALUES.table).len();
    let waiting = lock(&WINDOWS).graveyard.len();
    (tokens, waiting)
}

/// A `baml.host.Value`: a value this host owns, which BAML holds and passes
/// on but cannot look into. Sent to BAML it is registered under a token;
/// back from BAML it is the same value again.
///
/// One `HostValue` sent several times is sent under one token while BAML
/// still holds it. Two host values are equal when they hold the same value.
#[derive(Clone)]
pub struct HostValue(Arc<HostValueInner>);

impl HostValue {
    /// A host value around `value`.
    pub fn new<T: Any + Send + Sync>(value: T) -> Self {
        Self::from_arc(Arc::new(value))
    }

    /// A host value around a value already shared.
    pub fn from_arc(original: Arc<dyn Any + Send + Sync>) -> Self {
        Self(Arc::new(HostValueInner {
            original,
            token: Mutex::new(None),
        }))
    }

    /// A shared clone of the value.
    pub fn original(&self) -> Arc<dyn Any + Send + Sync> {
        Arc::clone(&self.0.original)
    }

    /// The value as a `T`; `None` when it is another type.
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.0.original.downcast_ref::<T>()
    }

    /// Writes tag 17 and the token (one more send of it).
    pub(crate) fn send(&self, w: &mut Writer<'_>) {
        let token = {
            let mut table = lock(&HOST_VALUES.table);
            let mut mine = lock(&self.0.token);
            match mine
                .and_then(|t| table.get_mut(&t).map(|entry| (t, entry)))
                .filter(|(_, (inner, _))| Arc::ptr_eq(inner, &self.0))
            {
                Some((t, (_, count))) => {
                    *count += 1;
                    t
                }
                None => {
                    let t = HOST_VALUES.next.fetch_add(1, Ordering::Relaxed);
                    table.insert(t, (Arc::clone(&self.0), 1));
                    *mine = Some(t);
                    t
                }
            }
        };
        w.u8(tag::HOST_VALUE);
        w.u64(token);
        w.sent.tokens.push(token);
    }

    /// The value a token names (tag 17 already read).
    pub(crate) fn from_token(token: u64) -> Result<Self, DecodeError> {
        if let Some((inner, _)) = lock(&HOST_VALUES.table).get(&token) {
            return Ok(Self(Arc::clone(inner)));
        }
        // Let go at zero, but kept for a window still open.
        lock(&WINDOWS)
            .graveyard
            .iter()
            .rev()
            .find(|(_, inner)| *lock(&inner.token) == Some(token))
            .map(|(_, inner)| Self(Arc::clone(inner)))
            .ok_or(DecodeError::DeadHostValue { token })
    }
}

impl PartialEq for HostValue {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.original, &other.0.original)
    }
}

impl std::fmt::Debug for HostValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostValue { .. }")
    }
}

impl crate::codec::Encode for HostValue {
    fn encode(&self, w: &mut Writer<'_>) {
        self.send(w);
    }
}

impl Decode for HostValue {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::HOST_VALUE => Self::from_token(r.u64()?),
            other => Err(DecodeError::UnknownTag { tag: other }),
        }
    }
}

impl EncodeDynamic for HostValue {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        self.send(w);
    }
}

impl FromDynamic for HostValue {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        if r.u8()? != tag::HOST_VALUE {
            return Ok(None);
        }
        Self::from_token(r.u64()?).map(Some)
    }
}

// ───────────── HostCallable ─────────────

/// `baml.errors.HostCallable`: an error of the host's own, raised by a
/// callback, which BAML carries as a throw. Uncaught, it comes back out of
/// the call as this, holding the original error ([`downcast_ref`],
/// [`original`]). `T` is the original's type: the erased default
/// `dyn Any + Send + Sync`, or a concrete type after [`downcast`].
///
/// [`downcast_ref`]: HostCallable::downcast_ref
/// [`original`]: HostCallable::original
/// [`downcast`]: HostCallable::downcast
pub struct HostCallable<T: ?Sized + Send + Sync = dyn Any + Send + Sync> {
    /// The original error's message.
    pub message: String,
    class_name: String,
    original: Arc<T>,
    value: HostValue,
}

impl<T: ?Sized + Send + Sync> HostCallable<T> {
    /// A shared clone of the original error.
    pub fn original(&self) -> Arc<T> {
        Arc::clone(&self.original)
    }

    /// The class name the error was raised with (the Rust type's name).
    pub fn class_name(&self) -> &str {
        &self.class_name
    }
}

impl HostCallable {
    /// The original as a `T`; `None` when it is another type.
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.original.downcast_ref::<T>()
    }

    /// The same error with its original typed as `T`, or itself back when
    /// the original is another type.
    pub fn downcast<T: Any + Send + Sync>(self) -> Result<HostCallable<T>, Self> {
        match Arc::downcast::<T>(self.original) {
            Ok(original) => Ok(HostCallable {
                message: self.message,
                class_name: self.class_name,
                original,
                value: self.value,
            }),
            Err(original) => Err(HostCallable {
                message: self.message,
                class_name: self.class_name,
                original,
                value: self.value,
            }),
        }
    }
}

impl<T: ?Sized + Send + Sync> std::fmt::Debug for HostCallable<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostCallable")
            .field("message", &self.message)
            .field("class_name", &self.class_name)
            .finish_non_exhaustive()
    }
}

impl<T: ?Sized + Send + Sync> std::fmt::Display for HostCallable<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.class_name, self.message)
    }
}

const HOST_CALLABLE: &str = "baml.errors.HostCallable";

impl HostCallable {
    /// The typed form of its five fields (tag 10's id already read).
    fn read_fields(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let message = r.string()?;
        let class_name = r.string()?;
        let _language = r.string()?;
        if r.bool()? {
            let _traceback = r.string()?;
        }
        let value = HostValue::decode(r)?;
        Ok(Self {
            message,
            class_name,
            original: value.original(),
            value,
        })
    }

    fn write_fields(w: &mut Writer<'_>, message: &str, class_name: &str, value: &HostValue) {
        w.str(message);
        w.str(class_name);
        w.str("rust");
        w.bool(false);
        value.send(w);
    }
}

impl Decode for HostCallable {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Self::read_fields(r)
    }
}

impl FromDynamic for HostCallable {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        if r.u8()? != tag::INSTANCE {
            return Ok(None);
        }
        let id = r.u32()?;
        if r.type_name(id) != Some(HOST_CALLABLE) {
            return Ok(None);
        }
        Self::read_fields(r).map(Some)
    }
}

/// A callback that fails with the `HostCallable` it got raises the original
/// again: the library builds a new `HostCallable` around the same value.
impl Throw for HostCallable {
    fn throw(&self, w: &mut Writer<'_>) -> u32 {
        Self::write_fields(w, &self.message, &self.class_name, &self.value);
        REPLY_HOST_ERROR
    }
}

// ───────────── replies ─────────────

/// A host call's answer.
#[doc(hidden)]
pub struct Reply {
    pub(crate) status: u32,
    pub(crate) bytes: Vec<u8>,
    pub(crate) sent: Sent,
}

impl Reply {
    fn build(
        linked: &Arc<Linked>,
        write: impl FnOnce(&mut Writer<'_>) -> u32,
    ) -> Result<Self, String> {
        let mut bytes = Vec::new();
        let mut w = Writer::new(&mut bytes, linked);
        let status = write(&mut w);
        match w.finish_sent() {
            Ok(sent) => Ok(Self {
                status,
                bytes,
                sent,
            }),
            Err((error, sent)) => {
                sent.undo();
                Err(error.to_string())
            }
        }
    }

    pub(crate) fn returned<R: EncodeDynamic + ?Sized>(value: &R, linked: &Arc<Linked>) -> Self {
        Self::build(linked, |w| {
            value.encode_dynamic(w);
            REPLY_RETURNED
        })
        .unwrap_or_else(|e| {
            Self::contract_violation(
                &format!("the callback's result cannot be sent: {e}"),
                linked,
            )
        })
    }

    pub(crate) fn thrown<E: Throw + ?Sized>(error: &E, linked: &Arc<Linked>) -> Self {
        Self::build(linked, |w| error.throw(w)).unwrap_or_else(|e| {
            Self::contract_violation(
                &format!("the callback's thrown value cannot be sent: {e}"),
                linked,
            )
        })
    }

    /// An error of the host's own type. A BAML error or panic the callback
    /// forwards from a nested call (an `Error` whose source is the value
    /// BAML threw, or that `ThrownValue`) goes back as BAML gave it: a throw
    /// stays a throw and a panic a panic. Anything else is a host error.
    pub(crate) fn host_error<E: std::error::Error + Send + Sync + 'static>(
        error: E,
        linked: &Arc<Linked>,
    ) -> Self {
        let forwarded = {
            let error: &(dyn std::error::Error + 'static) = &error;
            error
                .downcast_ref::<ThrownValue>()
                .or_else(|| error.source()?.downcast_ref::<ThrownValue>())
                .cloned()
        };
        if let Some(thrown) = forwarded {
            return Self::forward(&thrown, linked);
        }
        // Today's Rust back end: the message is the error's `Display`, the
        // class name its type's name, no traceback.
        let message = error.to_string();
        let class_name = std::any::type_name::<E>();
        let value = HostValue::new(error);
        Self::build(linked, |w| {
            HostCallable::write_fields(w, &message, class_name, &value);
            REPLY_HOST_ERROR
        })
        .unwrap_or_else(|e| {
            Self::contract_violation(&format!("the callback's error cannot be sent: {e}"), linked)
        })
    }

    /// A value BAML threw or panicked with in a nested call, sent back as
    /// such: a panic as the very bytes the library gave (the library takes
    /// back exactly the panic value it handed out), a throw as its value.
    fn forward(thrown: &ThrownValue, linked: &Arc<Linked>) -> Self {
        if thrown.is_panic() {
            let bytes = match thrown.bytes() {
                Some(bytes) => bytes.to_vec(),
                // A nested call's cancel or deadline (no bytes came): the
                // outer call ends as the Cancelled panic, as today.
                None => Self::cancelled_panic(thrown.message(), linked),
            };
            return Self {
                status: REPLY_PANIC,
                bytes,
                sent: Sent::default(),
            };
        }
        let status = REPLY_THREW;
        let value = thrown.value().clone();
        Self::build(linked, |w| {
            crate::value::encode_dynamic(&value, w);
            status
        })
        .unwrap_or_else(|e| {
            Self::contract_violation(&format!("the forwarded error cannot be sent: {e}"), linked)
        })
    }

    /// `baml.panics.Cancelled { message }`: tag 10 when the library lists
    /// the class, else by name (tag 13).
    fn cancelled_panic(message: &str, linked: &Arc<Linked>) -> Vec<u8> {
        const CLASS: &str = "baml.panics.Cancelled";
        let mut bytes = Vec::new();
        let mut w = Writer::new(&mut bytes, linked);
        if let Some(id) = linked.type_id_by_name(CLASS) {
            w.u8(tag::INSTANCE);
            w.u32(id);
            w.str(message);
        } else {
            w.u8(tag::UNLISTED_INSTANCE);
            w.str(CLASS);
            w.count(1);
            w.str("message");
            w.u8(tag::STRING);
            w.str(message);
        }
        let _ = w.finish_sent();
        bytes
    }

    /// A panic of the host's own: an instance of
    /// `baml.panics.HostContractViolation` (or its message, when the
    /// library does not list the class).
    pub(crate) fn contract_violation(message: &str, linked: &Arc<Linked>) -> Self {
        let mut bytes = Vec::new();
        let mut w = Writer::new(&mut bytes, linked);
        match linked.type_id_by_name("baml.panics.HostContractViolation") {
            Some(id) => {
                w.u8(tag::INSTANCE);
                w.u32(id);
                w.str(message);
                w.bool(false);
                w.bool(false);
            }
            None => {
                w.u8(tag::STRING);
                w.str(message);
            }
        }
        let sent = w.finish_sent().unwrap_or_else(|(_, sent)| sent);
        Self {
            status: REPLY_PANIC,
            bytes,
            sent,
        }
    }

    /// The callback panicked.
    fn panicked(payload: &(dyn Any + Send), linked: &Arc<Linked>) -> Self {
        let text = payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic".to_string());
        Self::contract_violation(&format!("the host callable panicked: {text}"), linked)
    }
}

// ───────────── host functions ─────────────

/// The future of one host call's answer.
#[doc(hidden)]
pub type HostFuture = Pin<Box<dyn Future<Output = Reply> + Send>>;

/// An erased closure: reads the arguments (a count, then each value
/// self-describing) and runs the closure (a sync one) or builds its future
/// (an async one). `Err` is an argument fault.
#[doc(hidden)]
pub type ErasedCall =
    Box<dyn Fn(&mut Reader<'_>, &Arc<Linked>) -> Result<HostFuture, String> + Send + Sync>;

pub(crate) struct HostFn {
    call: ErasedCall,
    linked: Arc<Linked>,
    /// Handles in replies to calls of it: the library reads a reply when
    /// the waiting BAML task resumes, which can be long after the reply,
    /// so they are kept until the closure is dropped (`HOST_FN_DROPPED`).
    pins: Mutex<Vec<Handle>>,
}

struct HostFns {
    next: AtomicU64,
    table: Mutex<HashMap<u64, Arc<HostFn>>>,
}

static HOST_FNS: LazyLock<HostFns> = LazyLock::new(|| HostFns {
    next: AtomicU64::new(1),
    table: Mutex::new(HashMap::new()),
});

/// Registers a closure for one send; its id.
pub(crate) fn register(call: ErasedCall, linked: &Arc<Linked>) -> u64 {
    let id = HOST_FNS.next.fetch_add(1, Ordering::Relaxed);
    lock(&HOST_FNS.table).insert(
        id,
        Arc::new(HostFn {
            call,
            linked: Arc::clone(linked),
            pins: Mutex::new(Vec::new()),
        }),
    );
    id
}

/// The tables of the SDK that registered host function `id`.
pub(crate) fn linked_of(id: u64) -> Option<Arc<Linked>> {
    lock(&HOST_FNS.table)
        .get(&id)
        .map(|f| Arc::clone(&f.linked))
}

/// Keeps the handles a reply to host function `id` sent until that host
/// function is dropped. One already dropped (a host call it still had,
/// answered late) keeps them for the life of the process: never too early.
pub(crate) fn keep_reply_pins(id: u64, pins: Vec<Handle>) {
    if pins.is_empty() {
        return;
    }
    let f = lock(&HOST_FNS.table).get(&id).cloned();
    match f {
        Some(f) => lock(&f.pins).extend(pins),
        None => lock(&UNOWNED_PINS).extend(pins),
    }
}

static UNOWNED_PINS: Mutex<Vec<Handle>> = Mutex::new(Vec::new());

/// `HOST_FN_DROPPED`: host calls already running hold their own reference.
pub(crate) fn host_fn_dropped(id: u64) {
    let gone = lock(&HOST_FNS.table).remove(&id);
    drop(gone);
}

/// How many host functions are registered.
#[doc(hidden)]
pub(crate) fn host_fn_count() -> usize {
    lock(&HOST_FNS.table).len()
}

/// The answer to one host call: the closure's future, or a reply at once
/// when the closure is unknown, its arguments do not fit, or it panicked.
/// `args` is the host call's bytes. Never fails: every host call gets a
/// reply.
pub(crate) fn dispatch(host_fn: u64, args: &[u8], fallback: &Arc<Linked>) -> HostFuture {
    let Some(f) = lock(&HOST_FNS.table).get(&host_fn).cloned() else {
        let reply = Reply::contract_violation(
            &format!("no host function {host_fn} is registered (it was released)"),
            fallback,
        );
        return Box::pin(std::future::ready(reply));
    };
    let linked = Arc::clone(&f.linked);
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut r = Reader::new(args, &linked);
        (f.call)(&mut r, &linked)
    }));
    match ran {
        Ok(Ok(future)) => Box::pin(CatchPanic {
            future,
            linked: Some(linked),
        }),
        Ok(Err(fault)) => Box::pin(std::future::ready(Reply::contract_violation(
            &format!("host callable arguments refused: {fault}"),
            &linked,
        ))),
        Err(payload) => Box::pin(std::future::ready(Reply::panicked(&*payload, &linked))),
    }
}

/// A host call's future that answers with a contract violation when the
/// closure's future panics.
struct CatchPanic {
    future: HostFuture,
    linked: Option<Arc<Linked>>,
}

impl Future for CatchPanic {
    type Output = Reply;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Reply> {
        let this = &mut *self;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            this.future.as_mut().poll(cx)
        })) {
            Ok(poll) => poll,
            Err(payload) => {
                let linked = this.linked.take().expect("polled after it finished");
                Poll::Ready(Reply::panicked(&*payload, &linked))
            }
        }
    }
}

/// Runs a future to its end on the calling thread (a host call of a sync
/// call: the calling thread waits for the answer anyway).
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        std::thread::park();
    }
}

// ───────────── the callback families ─────────────

/// A closure (sync or async, infallible or fallible) BAML can call. `Args`
/// is the tuple of its parameter types, `Ret` its result type; `Marker`
/// tells the closure shapes apart, so one generated parameter takes every
/// supported form:
///
/// - `Fn(..) -> Ret`;
/// - `Fn(..) -> Result<Ret, E>` with `E` a BAML value (a generated class,
///   enum or union): thrown as that value;
/// - `Fn(..) -> Result<Ret, E>` with `E: std::error::Error`: a host error,
///   which BAML catches as `baml.errors.HostCallable` and which comes back
///   out as [`HostCallable`] holding `E`. An [`Error`](crate::Error) from a
///   nested BAML call (or its [`ThrownValue`]) goes back as what BAML threw;
///
/// and the async (`Future`-returning) forms of all three.
pub trait HostCallback<Args, Ret, Marker>: Send + Sync + 'static {
    /// The BAML error type the closure throws: `Infallible`, the declared
    /// `E`, or [`HostCallable`].
    type Throws;
    #[doc(hidden)]
    fn erase(self) -> ErasedCall;

    /// Writes the argument: a closure is registered as a host function
    /// (kind 1 and its id); a function value BAML returned goes back as
    /// itself (kind 0 and its handle).
    #[doc(hidden)]
    fn send(self, w: &mut Writer<'_>)
    where
        Self: Sized,
    {
        let id = register(self.erase(), w.linked_arc());
        w.sent.host_fns.push(id);
        w.u8(1);
        w.u64(id);
    }
}

/// A function value BAML returned, passed back for a parameter of its
/// function type: the library gets its handle (kind 0), not a host function.
impl<Args, Ret, Throws> HostCallback<Args, Ret, markers::Function>
    for crate::BamlFunction<Args, Ret, Throws>
where
    Args: 'static,
    Ret: 'static,
    Throws: 'static,
{
    type Throws = Throws;

    fn erase(self) -> ErasedCall {
        Box::new(|_r, _linked| {
            Err("a function value is sent by its handle, not called back".to_string())
        })
    }

    fn send(self, w: &mut Writer<'_>) {
        self.encode(w);
    }
}

/// Marker types selecting a [`HostCallback`] family; never built.
pub mod markers {
    pub struct Sync;
    pub struct SyncTyped;
    pub struct SyncOpaque;
    pub struct Async;
    pub struct AsyncTyped;
    pub struct AsyncOpaque;
    pub struct Function;
}

fn arity(r: &mut Reader<'_>, n: usize) -> Result<(), String> {
    let got = r.count().map_err(|e| e.to_string())?;
    if got == n {
        Ok(())
    } else {
        Err(format!("{got} arguments for {n} parameters"))
    }
}

fn argument<A: FromDynamic>(r: &mut Reader<'_>, index: usize) -> Result<A, String> {
    A::from_dynamic(r)
        .map_err(|e| format!("argument {index}: {e}"))?
        .ok_or_else(|| format!("argument {index} is not a `{}`", std::any::type_name::<A>()))
}

fn ready(reply: Reply) -> HostFuture {
    Box::pin(std::future::ready(reply))
}

macro_rules! impl_host_callback {
    ($n:expr; $($A:ident $i:tt),*) => {
        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, R, $($A,)*> HostCallback<($($A,)*), R, markers::Sync> for F
        where
            F: Fn($($A),*) -> R + Send + Sync + 'static,
            R: EncodeDynamic,
            $($A: FromDynamic + Send + 'static,)*
        {
            type Throws = Infallible;
            fn erase(self) -> ErasedCall {
                Box::new(move |r, linked| {
                    arity(r, $n)?;
                    $(let $A = argument::<$A>(r, $i)?;)*
                    Ok(ready(Reply::returned(&self($($A),*), linked)))
                })
            }
        }

        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, R, E, $($A,)*> HostCallback<($($A,)*), R, markers::SyncTyped> for F
        where
            F: Fn($($A),*) -> Result<R, E> + Send + Sync + 'static,
            R: EncodeDynamic,
            E: Throw,
            $($A: FromDynamic + Send + 'static,)*
        {
            type Throws = E;
            fn erase(self) -> ErasedCall {
                Box::new(move |r, linked| {
                    arity(r, $n)?;
                    $(let $A = argument::<$A>(r, $i)?;)*
                    Ok(ready(match self($($A),*) {
                        Ok(value) => Reply::returned(&value, linked),
                        Err(error) => Reply::thrown(&error, linked),
                    }))
                })
            }
        }

        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, R, E, $($A,)*> HostCallback<($($A,)*), R, markers::SyncOpaque> for F
        where
            F: Fn($($A),*) -> Result<R, E> + Send + Sync + 'static,
            R: EncodeDynamic,
            E: std::error::Error + Send + Sync + 'static,
            $($A: FromDynamic + Send + 'static,)*
        {
            type Throws = HostCallable;
            fn erase(self) -> ErasedCall {
                Box::new(move |r, linked| {
                    arity(r, $n)?;
                    $(let $A = argument::<$A>(r, $i)?;)*
                    Ok(ready(match self($($A),*) {
                        Ok(value) => Reply::returned(&value, linked),
                        Err(error) => Reply::host_error(error, linked),
                    }))
                })
            }
        }

        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, Fut, R, $($A,)*> HostCallback<($($A,)*), R, markers::Async> for F
        where
            F: Fn($($A),*) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = R> + Send + 'static,
            R: EncodeDynamic,
            $($A: FromDynamic + Send + 'static,)*
        {
            type Throws = Infallible;
            fn erase(self) -> ErasedCall {
                Box::new(move |r, linked| {
                    arity(r, $n)?;
                    $(let $A = argument::<$A>(r, $i)?;)*
                    let future = self($($A),*);
                    let linked = Arc::clone(linked);
                    Ok(Box::pin(async move { Reply::returned(&future.await, &linked) }))
                })
            }
        }

        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, Fut, R, E, $($A,)*> HostCallback<($($A,)*), R, markers::AsyncTyped> for F
        where
            F: Fn($($A),*) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = Result<R, E>> + Send + 'static,
            R: EncodeDynamic,
            E: Throw,
            $($A: FromDynamic + Send + 'static,)*
        {
            type Throws = E;
            fn erase(self) -> ErasedCall {
                Box::new(move |r, linked| {
                    arity(r, $n)?;
                    $(let $A = argument::<$A>(r, $i)?;)*
                    let future = self($($A),*);
                    let linked = Arc::clone(linked);
                    Ok(Box::pin(async move {
                        match future.await {
                            Ok(value) => Reply::returned(&value, &linked),
                            Err(error) => Reply::thrown(&error, &linked),
                        }
                    }))
                })
            }
        }

        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, Fut, R, E, $($A,)*> HostCallback<($($A,)*), R, markers::AsyncOpaque> for F
        where
            F: Fn($($A),*) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = Result<R, E>> + Send + 'static,
            R: EncodeDynamic,
            E: std::error::Error + Send + Sync + 'static,
            $($A: FromDynamic + Send + 'static,)*
        {
            type Throws = HostCallable;
            fn erase(self) -> ErasedCall {
                Box::new(move |r, linked| {
                    arity(r, $n)?;
                    $(let $A = argument::<$A>(r, $i)?;)*
                    let future = self($($A),*);
                    let linked = Arc::clone(linked);
                    Ok(Box::pin(async move {
                        match future.await {
                            Ok(value) => Reply::returned(&value, &linked),
                            Err(error) => Reply::host_error(error, &linked),
                        }
                    }))
                })
            }
        }
    };
}

impl_host_callback!(0;);
impl_host_callback!(1; A1 0);
impl_host_callback!(2; A1 0, A2 1);
impl_host_callback!(3; A1 0, A2 1, A3 2);
impl_host_callback!(4; A1 0, A2 1, A3 2, A4 3);
impl_host_callback!(5; A1 0, A2 1, A3 2, A4 3, A5 4);
impl_host_callback!(6; A1 0, A2 1, A3 2, A4 3, A5 4, A6 5);
impl_host_callback!(7; A1 0, A2 1, A3 2, A4 3, A5 4, A6 5, A7 6);
impl_host_callback!(8; A1 0, A2 1, A3 2, A4 3, A5 4, A6 5, A7 6, A8 7);

// ───────────── host calls of finished calls ─────────────

/// Host calls whose call has already returned (tasks it left running) run
/// here: one thread, started on first use, polls their futures; each wakes
/// it through its own waker. Bounded: one thread whatever the number.
pub(crate) struct Orphans {
    queue: Mutex<Vec<Arc<OrphanTask>>>,
    thread: std::sync::OnceLock<std::thread::Thread>,
}

struct OrphanTask {
    future: Mutex<Option<Pin<Box<dyn Future<Output = ()> + Send>>>>,
}

struct OrphanWaker(Arc<OrphanTask>);

impl Wake for OrphanWaker {
    fn wake(self: Arc<Self>) {
        ORPHANS.push(Arc::clone(&self.0));
    }
}

pub(crate) static ORPHANS: LazyLock<Orphans> = LazyLock::new(|| Orphans {
    queue: Mutex::new(Vec::new()),
    thread: std::sync::OnceLock::new(),
});

impl Orphans {
    /// Runs `future` on the orphan thread.
    pub(crate) fn spawn(&'static self, future: impl Future<Output = ()> + Send + 'static) {
        self.push(Arc::new(OrphanTask {
            future: Mutex::new(Some(Box::pin(future))),
        }));
    }

    fn push(&'static self, task: Arc<OrphanTask>) {
        lock(&self.queue).push(task);
        let thread = self.thread.get_or_init(|| {
            std::thread::Builder::new()
                .name("baml-native-host-calls".to_string())
                .spawn(move || self.run())
                .map(|h| h.thread().clone())
                .unwrap_or_else(|e| panic!("cannot start the host-call thread: {e}"))
        });
        thread.unpark();
    }

    fn run(&'static self) {
        loop {
            let ready = std::mem::take(&mut *lock(&self.queue));
            if ready.is_empty() {
                std::thread::park();
                continue;
            }
            for task in ready {
                let waker = Waker::from(Arc::new(OrphanWaker(Arc::clone(&task))));
                let mut cx = Context::from_waker(&waker);
                // Taken out of its slot while polled: user code runs with
                // no lock of this crate held.
                let Some(mut future) = lock(&task.future).take() else {
                    continue;
                };
                if future.as_mut().poll(&mut cx).is_pending() {
                    *lock(&task.future) = Some(future);
                }
            }
        }
    }
}

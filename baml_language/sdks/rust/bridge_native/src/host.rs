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
//! received before that event may still be decoded (see `Window`).

use std::{
    any::Any,
    collections::{BTreeMap, HashMap},
    convert::Infallible,
    future::Future,
    pin::Pin,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    time::Instant,
};

use super::{
    DecodeError, Reader, Writer,
    codec::{BamlType, Decode, EncodeDynamic, FromDynamic, Throw},
    error::ThrownValue,
    function::Handle,
    library::Linked,
    realized_ty::RealizedTy,
    tag,
};

/// Reply statuses (`baml_lib.h`).
pub(crate) const REPLY_RETURNED: u32 = 0;
pub(crate) const REPLY_THREW: u32 = 1;
pub(crate) const REPLY_HOST_ERROR: u32 = 2;
pub(crate) const REPLY_PANIC: u32 = 3;

/// A deadline or a cancel: today's class and message.
pub(crate) const CANCELLED_CLASS: &str = "baml.panics.Cancelled";
pub(crate) const CANCELLED_MESSAGE: &str = "operation cancelled";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ───────────── what one encoding sent ─────────────

/// Which loaded library image and generation a host registration belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Generation {
    pub(crate) load: usize,
    pub(crate) generation: Option<u64>,
}

/// What bytes a [`Writer`] wrote hand over to the library: host values
/// (counted per send, per library generation), host functions (registered for
/// these bytes) and handles (pinned until the call ends).
#[derive(Default)]
pub(crate) struct Sent {
    pub(crate) tokens: Vec<(u64, Generation)>,
    pub(crate) host_fns: Vec<u64>,
    pub(crate) pins: Vec<Handle>,
}

impl Sent {
    /// The library did not take the bytes (refused before reading them, or
    /// they were never sent): give back what was counted or registered.
    pub(crate) fn undo(self) {
        for (token, owner) in self.tokens {
            host_value_dropped(token, owner);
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
            dispose(gone);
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
    /// Values whose count reached zero: the window number current then, the
    /// token they were let go under (a later send of the same value takes
    /// a new token), and the value.
    graveyard: Vec<(u64, u64, Arc<HostValueInner>)>,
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
        dispose_host_values(freed);
    }
}

/// The graveyard entries no open window can still need.
fn take_free(w: &mut Windows) -> Vec<Arc<HostValueInner>> {
    let oldest = w.open.keys().next().copied().unwrap_or(u64::MAX);
    let mut freed = Vec::new();
    w.graveyard.retain(|(at, _, inner)| {
        if oldest >= *at {
            freed.push(Arc::clone(inner));
            false
        } else {
            true
        }
    });
    freed
}

// ───────────── where user values are dropped ─────────────

thread_local! {
    /// Set on the library's event thread, where no user code may run.
    static EVENT_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks the calling thread as the event thread.
pub(crate) fn mark_event_thread() {
    EVENT_THREAD.with(|c| c.set(true));
}

/// Drops a value that can hold user values (closures and their captures,
/// host values): inside `catch_unwind`, so a `Drop` that panics fails
/// nothing else, and never on the event thread (it goes to the host-call
/// threads instead), so a `Drop` that blocks or panics never holds up
/// results or drop notices.
pub(crate) fn dispose<T: Send + 'static>(value: T) {
    if EVENT_THREAD.with(std::cell::Cell::get) {
        ORPHANS.spawn(async move { drop_user(value) });
    } else {
        drop_user(value);
    }
}

fn drop_user<T>(value: T) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(value)));
}

/// Host values let go: only those this crate held the last reference to
/// carry a user `Drop` here (elsewhere the user's own clone drops last).
fn dispose_host_values(freed: Vec<Arc<HostValueInner>>) {
    let last: Vec<HostValueInner> = freed.into_iter().filter_map(Arc::into_inner).collect();
    if !last.is_empty() {
        dispose(last);
    }
}

// ───────────── host values ─────────────

struct HostValueInner {
    original: Arc<dyn Any + Send + Sync>,
    /// The token this value was last sent under (the registry may have let
    /// it go since).
    token: Mutex<Option<u64>>,
}

struct HostValueEntry {
    inner: Arc<HostValueInner>,
    /// Sends not yet dropped, per library generation.
    counts: HashMap<Generation, u64>,
}

struct HostValues {
    next: AtomicU64,
    /// token → (value, sends not yet dropped per library generation).
    table: Mutex<HashMap<u64, HostValueEntry>>,
}

static HOST_VALUES: LazyLock<HostValues> = LazyLock::new(|| HostValues {
    next: AtomicU64::new(1),
    table: Mutex::new(HashMap::new()),
});

/// A `HOST_VALUE_DROPPED` (or a send the library never took): one send of
/// `token` fewer for `owner`. At zero across all generations the value waits
/// for the windows open now.
pub(crate) fn host_value_dropped(token: u64, owner: Generation) {
    let freed = {
        let mut table = lock(&HOST_VALUES.table);
        let Some(entry) = table.get_mut(&token) else {
            return;
        };
        match entry.counts.get_mut(&owner) {
            Some(count) if *count > 1 => {
                *count -= 1;
                return;
            }
            Some(_) => {
                entry.counts.remove(&owner);
            }
            None => return,
        }
        if !entry.counts.is_empty() {
            return;
        }
        let Some(entry) = table.remove(&token) else {
            return;
        };
        // Into the graveyard before the table's lock is let go: a decode
        // that misses the token in the table then finds it there.
        let mut w = lock(&WINDOWS);
        let at = w.next;
        w.graveyard.push((at, token, entry.inner));
        take_free(&mut w)
    };
    dispose_host_values(freed);
}

/// Retires every host callback and host value send belonging to `owner`
/// (a library generation that shut down or was replaced). Other libraries'
/// and generations' registrations stay intact; host values whose last live
/// send was retired still wait in the graveyard for any open decode window.
pub(crate) fn retire_generation(owner: Generation) {
    let gone_fns: Vec<Arc<HostFn>> = {
        let mut fns = lock(&HOST_FNS.table);
        let ids: Vec<u64> = fns
            .iter()
            .filter_map(|(&id, f)| (f.owner == owner).then_some(id))
            .collect();
        ids.into_iter().filter_map(|id| fns.remove(&id)).collect()
    };
    for f in gone_fns {
        dispose_host_fn(Some(f));
    }
    let freed = {
        let mut table = lock(&HOST_VALUES.table);
        let mut retired = Vec::new();
        let tokens: Vec<u64> = table
            .iter_mut()
            .filter_map(|(&token, entry)| {
                entry.counts.remove(&owner)?;
                entry.counts.is_empty().then_some(token)
            })
            .collect();
        for token in tokens {
            if let Some(entry) = table.remove(&token) {
                retired.push((token, entry.inner));
            }
        }
        if retired.is_empty() {
            Vec::new()
        } else {
            let mut w = lock(&WINDOWS);
            let at = w.next;
            for (token, inner) in retired {
                w.graveyard.push((at, token, inner));
            }
            take_free(&mut w)
        }
    };
    dispose_host_values(freed);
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
        let owner = w.generation();
        let token = {
            let mut table = lock(&HOST_VALUES.table);
            let mut mine = lock(&self.0.token);
            match mine
                .and_then(|t| table.get_mut(&t).map(|entry| (t, entry)))
                .filter(|(_, entry)| Arc::ptr_eq(&entry.inner, &self.0))
            {
                Some((t, entry)) => {
                    *entry.counts.entry(owner).or_default() += 1;
                    t
                }
                None => {
                    let t = HOST_VALUES.next.fetch_add(1, Ordering::Relaxed);
                    table.insert(
                        t,
                        HostValueEntry {
                            inner: Arc::clone(&self.0),
                            counts: HashMap::from([(owner, 1)]),
                        },
                    );
                    *mine = Some(t);
                    t
                }
            }
        };
        w.u8(tag::HOST_VALUE);
        w.u64(token);
        w.sent.tokens.push((token, owner));
    }

    /// The value a token names (tag 17 already read).
    pub(crate) fn from_token(token: u64) -> Result<Self, DecodeError> {
        if let Some(entry) = lock(&HOST_VALUES.table).get(&token) {
            return Ok(Self(Arc::clone(&entry.inner)));
        }
        // Let go at zero, but kept for a window still open: found by the
        // token it was let go under, which the value itself no longer
        // holds once it was sent again.
        lock(&WINDOWS)
            .graveyard
            .iter()
            .rev()
            .find(|(_, t, _)| *t == token)
            .map(|(_, _, inner)| Self(Arc::clone(inner)))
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

impl super::codec::Encode for HostValue {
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
    fn read_from_handle(
        handle: &super::handles::ObjectHandle,
        type_id: u32,
    ) -> Result<Self, DecodeError> {
        let read_field = |idx: u32| -> Result<Vec<u8>, DecodeError> {
            handle
                .field_get_bytes(type_id, idx)
                .map_err(|_| DecodeError::WrongType {
                    expected: "baml.errors.HostCallable",
                    got: "unreadable HostCallable field",
                })
        };
        let msg_bytes = read_field(0)?;
        let message = {
            let mut r = Reader::new(&msg_bytes, handle.linked());
            String::decode(&mut r)?
        };
        let cls_bytes = read_field(1)?;
        let class_name = {
            let mut r = Reader::new(&cls_bytes, handle.linked());
            String::decode(&mut r)?
        };
        let val_bytes = read_field(4)?;
        let value = {
            let mut r = Reader::new(&val_bytes, handle.linked());
            HostValue::decode(&mut r)?
        };
        Ok(Self {
            message,
            class_name,
            original: value.original(),
            value,
        })
    }

    fn write_fields(w: &mut Writer<'_>, message: &str, class_name: &str, value: &HostValue) {
        w.count(5);
        w.slot_string(message);
        w.slot_string(class_name);
        w.slot_string("rust");
        w.slot_null();
        value.send(w);
    }
}

impl BamlType for HostCallable {
    fn baml_type() -> serde_json::Value {
        super::typed::named_type("class", HOST_CALLABLE, vec![])
    }

    fn realized_ty(linked: &Linked) -> RealizedTy {
        RealizedTy::Class(linked.wire_head_by_name(HOST_CALLABLE), Box::new([]))
    }
}

impl Decode for HostCallable {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Self::from_dynamic(r)?.ok_or(DecodeError::WrongType {
            expected: "baml.errors.HostCallable",
            got: "another value",
        })
    }
}

impl FromDynamic for HostCallable {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        let pos = r.position();
        if r.u8()? != tag::REF_HANDLE {
            r.seek(pos);
            return Ok(None);
        }
        let id_pos = r.position();
        let id = r.u64()?;
        let kind = r.u8()?;
        let rtid = r.u32()?;
        if kind != super::handles::handle_kind::INSTANCE {
            r.seek(pos);
            return Ok(None);
        }
        let actual = r.resolve_handle_ty(id, rtid)?;
        if !Self::matches_handle_ty(r.linked(), &actual) {
            r.seek(pos);
            return Ok(None);
        }
        let handle = r.adopt_handle(id_pos, id)?;
        Self::from_resolved_handle(r.linked_arc(), handle, kind, rtid, actual).map(Some)
    }

    fn from_resolved_handle(
        linked: Arc<Linked>,
        handle: Handle,
        _kind: u8,
        rtid: u32,
        actual: Arc<RealizedTy>,
    ) -> Result<Self, DecodeError> {
        let type_id = match actual.as_ref() {
            RealizedTy::Class(head, _) => head.describe_type_id.unwrap_or(rtid),
            _ => rtid,
        };
        Self::read_from_handle(
            &super::handles::ObjectHandle::from_parts(handle, linked),
            type_id,
        )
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
    pub(crate) bytes: super::wire::EncodeBuf,
    pub(crate) sent: Sent,
}

impl Reply {
    fn build(
        linked: &Arc<Linked>,
        write: impl FnOnce(&mut Writer<'_>) -> u32,
    ) -> Result<Self, String> {
        let mut bytes = super::wire::EncodeBuf::new();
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
            Self::bridge_failure(
                &format!("the callback's result cannot be sent: {e}"),
                linked,
            )
        })
    }

    pub(crate) fn thrown<E: Throw + ?Sized>(error: &E, linked: &Arc<Linked>) -> Self {
        Self::build(linked, |w| error.throw(w)).unwrap_or_else(|e| {
            Self::bridge_failure(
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
            Self::bridge_failure(&format!("the callback's error cannot be sent: {e}"), linked)
        })
    }

    /// A value BAML threw or panicked with in a nested call, sent back as
    /// such: a panic as the very bytes the library gave (the library takes
    /// back exactly the panic value it handed out), a throw as its value.
    fn forward(thrown: &ThrownValue, linked: &Arc<Linked>) -> Self {
        if thrown.is_panic() {
            let bytes = match thrown.bytes() {
                Some(bytes) => super::wire::EncodeBuf::from_slice(bytes),
                // A nested call's cancel or deadline (no bytes came): the
                // outer call ends as the Cancelled panic, as today.
                None => Self::panic_bytes(CANCELLED_CLASS, thrown.message(), linked),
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
            super::value::encode_dynamic(&value, w);
            status
        })
        .unwrap_or_else(|e| {
            Self::bridge_failure(&format!("the forwarded error cannot be sent: {e}"), linked)
        })
    }

    fn panic_bytes(class: &str, message: &str, linked: &Arc<Linked>) -> super::wire::EncodeBuf {
        let mut bytes = super::wire::EncodeBuf::new();
        let mut w = Writer::new(&mut bytes, linked);
        w.u8(tag::PANIC_RECORD);
        w.str(class);
        w.count(1);
        w.str("message");
        w.slot_string(message);
        let _ = w.finish_sent();
        bytes
    }

    /// The answer to a host call the host gave up on: the call ran out of
    /// time while the callback had not finished, or its future was dropped.
    /// The library ends the call as it does for a reply that comes too late.
    pub(crate) fn cancelled(linked: &Arc<Linked>) -> Self {
        Self {
            status: REPLY_PANIC,
            bytes: Self::panic_bytes(CANCELLED_CLASS, CANCELLED_MESSAGE, linked),
            sent: Sent::default(),
        }
    }

    /// A panic of the host's own: an instance of
    /// `baml.panics.HostContractViolation` as a flat `PANIC_RECORD`.
    #[allow(dead_code)]
    fn contract_violation(message: &str, linked: &Arc<Linked>) -> Self {
        let mut bytes = super::wire::EncodeBuf::new();
        let mut w = Writer::new(&mut bytes, linked);
        w.u8(tag::PANIC_RECORD);
        w.str("baml.panics.HostContractViolation");
        w.count(3);
        w.str("message");
        w.slot_string(message);
        w.str("class_name");
        w.slot_null();
        w.str("language");
        w.slot_null();
        let sent = w.finish_sent().unwrap_or_else(|(_, sent)| sent);
        Self {
            status: REPLY_PANIC,
            bytes,
            sent,
        }
    }

    /// The callback panicked: `baml.panics.SdkPanic`, as today, with
    /// today's message (less the async runtime's task number), when the
    /// library lists the class; else a contract violation.
    fn panicked(payload: &(dyn Any + Send), what: &str, linked: &Arc<Linked>) -> Self {
        let text = payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned());
        let detail = match text {
            Some(text) => format!("panicked with message {text:?}"),
            None => "panicked".to_string(),
        };
        Self::bridge_failure(&format!("{what}: {detail}"), linked)
    }

    /// A failure of the SDK's own (a callback that panicked, a result or
    /// thrown value it cannot send): `baml.panics.SdkPanic` with today's
    /// message, `VM internal error: bridge failure: …`, when the library
    /// lists the class; else a contract violation.
    pub(crate) fn bridge_failure(what: &str, linked: &Arc<Linked>) -> Self {
        let message = format!("VM internal error: bridge failure: {what}");
        Self {
            status: REPLY_PANIC,
            bytes: Self::panic_bytes("baml.panics.SdkPanic", &message, linked),
            sent: Sent::default(),
        }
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
    owner: Generation,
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
pub(crate) fn register(call: ErasedCall, linked: &Arc<Linked>, owner: Generation) -> u64 {
    let id = HOST_FNS.next.fetch_add(1, Ordering::Relaxed);
    lock(&HOST_FNS.table).insert(
        id,
        Arc::new(HostFn {
            call,
            linked: Arc::clone(linked),
            owner,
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

/// `HOST_FN_DROPPED`: host calls already running hold their own reference.
pub(crate) fn host_fn_dropped(id: u64) {
    let gone = lock(&HOST_FNS.table).remove(&id);
    dispose_host_fn(gone);
}

/// A host function let go: its closure is dropped by [`dispose`] when this
/// was the last reference (a host call still running holds another).
fn dispose_host_fn(f: Option<Arc<HostFn>>) {
    if let Some(f) = f.and_then(Arc::into_inner) {
        dispose(f);
    }
}

/// How many host functions are registered.
#[doc(hidden)]
pub(crate) fn host_fn_count() -> usize {
    lock(&HOST_FNS.table).len()
}

/// The answer to one host call: the closure's future, or a reply at once
/// when the closure is unknown, its arguments do not fit, or it panicked
/// (each `baml.panics.SdkPanic`, a bridge failure, as today).
/// `args` is the host call's bytes. Never fails: every host call gets a
/// reply.
pub(crate) fn dispatch(host_fn: u64, args: &[u8], fallback: &Arc<Linked>) -> HostFuture {
    let Some(f) = lock(&HOST_FNS.table).get(&host_fn).cloned() else {
        let reply = Reply::bridge_failure(
            "no host callable is registered for the dispatched key",
            fallback,
        );
        return Box::pin(std::future::ready(reply));
    };
    let linked = Arc::clone(&f.linked);
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut r = Reader::new(args, &linked);
        (f.call)(&mut r, &linked)
    }));
    dispose_host_fn(Some(f));
    match ran {
        Ok(Ok(future)) => Box::pin(CatchPanic {
            future: Some(future),
            linked: Some(linked),
        }),
        Ok(Err(fault)) => Box::pin(std::future::ready(Reply::bridge_failure(
            &format!("host callable arguments refused: {fault}"),
            &linked,
        ))),
        Err(payload) => Box::pin(std::future::ready(Reply::panicked(
            &*payload,
            "host callable panicked during invocation",
            &linked,
        ))),
    }
}

/// A host call's future that answers with an `SdkPanic` when the
/// closure's future panics, and drops it inside `catch_unwind` (a panic in
/// its `Drop` fails nothing else).
struct CatchPanic {
    future: Option<HostFuture>,
    linked: Option<Arc<Linked>>,
}

fn drop_quietly(future: Option<HostFuture>) {
    if future.is_some() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(future)));
    }
}

impl Future for CatchPanic {
    type Output = Reply;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Reply> {
        let this = &mut *self;
        let Some(future) = this.future.as_mut() else {
            return Poll::Pending;
        };
        let polled =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| future.as_mut().poll(cx)));
        let reply = match polled {
            Ok(Poll::Pending) => return Poll::Pending,
            Ok(Poll::Ready(reply)) => reply,
            Err(payload) => {
                let linked = this.linked.take().expect("polled after it finished");
                Reply::panicked(&*payload, "host callable panicked", &linked)
            }
        };
        drop_quietly(this.future.take());
        Poll::Ready(reply)
    }
}

impl Drop for CatchPanic {
    fn drop(&mut self) {
        drop_quietly(self.future.take());
    }
}

/// Runs a future to its end on the calling thread (a host call of a sync
/// call: the calling thread waits for the answer anyway), or until
/// `deadline` (`None` when it passed first; the future is dropped).
///
/// Each run has its own wake flag: a nested run on the same thread (a
/// callback that makes another sync call) takes the thread's unpark token
/// too, so the flag, not the token, says whether this future was woken.
/// Polls `future` on the current thread until it resolves, `deadline` expires,
/// or `is_cancelled()` returns `true` (returning `None` and dropping `future`).
///
/// Each run has its own wake flag: a nested run on the same thread (a
/// callback that makes another sync call) takes the thread's unpark token
/// too, so the flag, not the token, says whether this future was woken.
/// When `has_cancel` is `true`, parking is bounded to a short poll interval so
/// external cancel-token firing is observed promptly even when `deadline` is
/// `None`.
pub(crate) fn block_on_simple<F: Future>(future: F) -> F::Output {
    block_on_cancellable(future, None, false, || false)
        .expect("non-cancellable future always completes")
}

pub(crate) fn block_on_cancellable<F: Future>(
    future: F,
    deadline: Option<Instant>,
    has_cancel: bool,
    mut is_cancelled: impl FnMut() -> bool,
) -> Option<F::Output> {
    const CANCEL_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(5);
    struct Signal {
        thread: std::thread::Thread,
        woken: AtomicBool,
    }
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.woken.store(true, Ordering::Release);
            self.thread.unpark();
        }
    }
    let signal = Arc::new(Signal {
        thread: std::thread::current(),
        woken: AtomicBool::new(false),
    });
    let waker = Waker::from(Arc::clone(&signal));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return Some(out);
        }
        // After every pending poll, whatever the flag says: a future that
        // wakes itself before returning `Pending` sets the flag every time,
        // and the wait below would never be reached.
        if deadline.is_some_and(|at| Instant::now() >= at) || (has_cancel && is_cancelled()) {
            return None;
        }
        while !signal.woken.swap(false, Ordering::Acquire) {
            if has_cancel && is_cancelled() {
                return None;
            }
            match (deadline, has_cancel) {
                (None, false) => std::thread::park(),
                (None, true) => std::thread::park_timeout(CANCEL_POLL_INTERVAL),
                (Some(at), false) => {
                    let now = Instant::now();
                    if now >= at {
                        return None;
                    }
                    std::thread::park_timeout(at - now);
                }
                (Some(at), true) => {
                    let now = Instant::now();
                    if now >= at {
                        return None;
                    }
                    std::thread::park_timeout((at - now).min(CANCEL_POLL_INTERVAL));
                }
            }
        }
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
///   out as [`HostCallable`] holding `E`. An [`Error`](super::Error) from a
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
        let owner = w.generation();
        let id = register(self.erase(), w.linked_arc(), owner);
        w.sent.host_fns.push(id);
        w.u8(tag::HOST_FN);
        w.u64(id);
    }
}

/// A function value BAML returned, passed back for a parameter of its
/// function type: the library gets its handle (kind 0), not a host function.
impl<Args, Ret, Throws> HostCallback<Args, Ret, markers::Function>
    for super::BamlFunction<Args, Ret, Throws>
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

/// Host calls whose call has already returned (tasks it left running), and
/// user values dropped off the event thread, run here: a pool of threads,
/// started on demand. A task woken goes to an idle thread, or to a new one
/// when none is idle, so a callback that blocks holds only its own thread;
/// a thread idle for [`IDLE_EXIT`] ends. A task waiting on its future
/// holds no thread.
pub(crate) struct Orphans {
    /// Threads waiting for a task.
    idle: Mutex<Vec<Arc<Worker>>>,
    /// Tasks no thread could be started for: the next thread to finish a
    /// task takes them.
    backlog: Mutex<Vec<Arc<OrphanTask>>>,
}

const IDLE_EXIT: std::time::Duration = std::time::Duration::from_secs(10);

struct Worker {
    thread: std::sync::OnceLock<std::thread::Thread>,
    task: Mutex<Option<Arc<OrphanTask>>>,
}

type OrphanFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// One task: its future (taken out while polled) and its phase.
struct OrphanTask {
    state: Mutex<TaskState>,
}

struct TaskState {
    future: Option<OrphanFuture>,
    phase: Phase,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waiting for a wake.
    Idle,
    /// Handed to a thread, not yet polled.
    Scheduled,
    /// Being polled.
    Running,
    /// Woken while polled: the same thread polls again.
    Notified,
    Done,
}

struct OrphanWaker(Arc<OrphanTask>);

impl Wake for OrphanWaker {
    fn wake(self: Arc<Self>) {
        OrphanTask::schedule(&self.0);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        OrphanTask::schedule(&self.0);
    }
}

pub(crate) static ORPHANS: LazyLock<Orphans> = LazyLock::new(|| Orphans {
    idle: Mutex::new(Vec::new()),
    backlog: Mutex::new(Vec::new()),
});

impl OrphanTask {
    fn schedule(task: &Arc<Self>) {
        {
            let mut st = lock(&task.state);
            match st.phase {
                Phase::Idle => st.phase = Phase::Scheduled,
                Phase::Running => {
                    st.phase = Phase::Notified;
                    return;
                }
                Phase::Scheduled | Phase::Notified | Phase::Done => return,
            }
        }
        ORPHANS.push(Arc::clone(task));
    }

    /// Polls the future until it is pending with no wake in between, or
    /// done. User code runs with no lock of this crate held.
    fn run(task: &Arc<Self>) {
        let Some(mut future) = ({
            let mut st = lock(&task.state);
            let future = st.future.take();
            if future.is_some() {
                st.phase = Phase::Running;
            }
            future
        }) else {
            return;
        };
        let waker = Waker::from(Arc::new(OrphanWaker(Arc::clone(task))));
        let mut cx = Context::from_waker(&waker);
        loop {
            let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                future.as_mut().poll(&mut cx)
            }));
            let mut st = lock(&task.state);
            if matches!(polled, Ok(Poll::Pending)) {
                if st.phase == Phase::Notified {
                    st.phase = Phase::Running;
                    continue;
                }
                st.phase = Phase::Idle;
                st.future = Some(future);
                return;
            }
            st.phase = Phase::Done;
            drop(st);
            drop_user(future);
            return;
        }
    }
}

impl Orphans {
    /// Runs `future` on a host-call thread.
    pub(crate) fn spawn(&'static self, future: impl Future<Output = ()> + Send + 'static) {
        self.push(Arc::new(OrphanTask {
            state: Mutex::new(TaskState {
                future: Some(Box::pin(future)),
                phase: Phase::Scheduled,
            }),
        }));
    }

    /// Hands a scheduled task to an idle thread, or to a new one.
    fn push(&'static self, task: Arc<OrphanTask>) {
        let idle = lock(&self.idle).pop();
        if let Some(worker) = idle {
            *lock(&worker.task) = Some(task);
            if let Some(thread) = worker.thread.get() {
                thread.unpark();
            }
            return;
        }
        let worker = Arc::new(Worker {
            thread: std::sync::OnceLock::new(),
            task: Mutex::new(None),
        });
        let first = Arc::clone(&task);
        let started = std::thread::Builder::new()
            .name("baml-native-host-calls".to_string())
            .spawn(move || self.work(&worker, first));
        if started.is_err() {
            lock(&self.backlog).push(task);
        }
    }

    fn work(&'static self, me: &Arc<Worker>, first: Arc<OrphanTask>) {
        let _ = me.thread.set(std::thread::current());
        let mut next = Some(first);
        loop {
            while let Some(task) = next.take() {
                OrphanTask::run(&task);
                next = lock(&self.backlog).pop();
            }
            lock(&self.idle).push(Arc::clone(me));
            let until = Instant::now() + IDLE_EXIT;
            loop {
                if let Some(task) = lock(&me.task).take() {
                    next = Some(task);
                    break;
                }
                let now = Instant::now();
                if now < until {
                    std::thread::park_timeout(until - now);
                    continue;
                }
                let mut idle = lock(&self.idle);
                if let Some(at) = idle.iter().position(|w| Arc::ptr_eq(w, me)) {
                    idle.remove(at);
                    return;
                }
                drop(idle);
                // Taken from the idle list just now: its task is on the way.
                std::thread::park();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_on_cancellable_drops_pending_future_when_cancelled_without_deadline() {
        struct PendingTrackDrop(Arc<AtomicBool>);
        impl Future for PendingTrackDrop {
            type Output = u32;
            fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
                Poll::Pending
            }
        }
        impl Drop for PendingTrackDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let cancelled = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicBool::new(false));
        let c_bg = Arc::clone(&cancelled);
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(15));
            c_bg.store(true, Ordering::Release);
        });

        let out = block_on_cancellable(PendingTrackDrop(Arc::clone(&dropped)), None, true, || {
            cancelled.load(Ordering::Acquire)
        });
        t.join().unwrap();
        assert_eq!(out, None);
        assert!(dropped.load(Ordering::Acquire));
    }
}

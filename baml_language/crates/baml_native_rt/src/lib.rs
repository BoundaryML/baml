//! BEP-092 Rust native runtime API types and C-ABI glue helpers.
//!
//! The types here are for the standard library. The Rust functions that people
//! write use [`api`]. A safety fix in one has to be checked in the other.
//!
//! Layered directly on `bex2_heap_types` internally while presenting a completely
//! safe, borrow-checked public API (`Gc<'s>`, `Ref<'a, M>`, `Root<'s, M>`,
//! `AsyncCx<'s>`, `AsyncGc<'s, 'gc>`, `AsyncRoot<'s, M>`, `ArrayBuilder`,
//! `MapBuilder`, `BamlBytes`, `BamlStr`) with zero raw pointers and zero
//! `bex2_heap_types` re-exports.

#![allow(unsafe_code, clippy::missing_safety_doc)]

use std::{
    any::TypeId,
    borrow::Borrow,
    cell::Cell,
    cmp::Ordering as CmpOrdering,
    collections::BTreeMap,
    convert::Infallible,
    ffi::c_void,
    fmt,
    future::Future,
    hash::{Hash, Hasher},
    marker::PhantomData,
    mem::ManuallyDrop,
    ops::{Deref, DerefMut},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, RawWaker, RawWakerVTable, Waker},
};

pub use baml_type;
pub use bex2_blocking::{
    BlockingPool, BlockingTask, CancelFlag, spawn_blocking, spawn_blocking_cancellable,
};
#[cfg(feature = "tokio")]
pub use bex2_tokio_compat::{
    Elapsed, TokioBridge, TokioTask, sleep, timeout, tokio_spawn, tokio_spawn_blocking,
};
#[cfg(feature = "serde")]
pub use serde;

pub mod api;
mod call;
pub mod host;
mod std_define;

/// Unified host system-operation (`sysops`) policy enforcement helpers matching
/// `bex2_abi::SysopKind` discriminants.
pub mod sysop {
    pub const CLOCK: u8 = 0;
    pub const RANDOM: u8 = 1;
    pub const OUTPUT: u8 = 2;
    pub const ENV: u8 = 3;
    pub const ARGS: u8 = 4;
    pub const FILESYSTEM: u8 = 5;
    pub const HTTP: u8 = 6;
    pub const WEBSOCKET: u8 = 7;
    pub const NET: u8 = 8;
    pub const PROCESS: u8 = 9;
    pub const RUNTIME_COMPILE: u8 = 10;

    /// Effective fulfillment mode for a capability (`bex2_abi::SysopPolicy`).
    #[repr(u8)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Policy {
        Native = 0,
        HostDelegated = 1,
        Denied = 2,
    }

    /// Returns the active embedding policy for `kind` via a single atomic read.
    #[inline]
    #[must_use]
    pub fn policy(kind: u8) -> Policy {
        // SAFETY: `bex2_runtime` exports `baml_native_rt_sysop_policy` (pure atomic read).
        match unsafe { crate::ffi::baml_native_rt_sysop_policy(kind) } {
            0 => Policy::Native,
            1 => Policy::HostDelegated,
            _ => Policy::Denied,
        }
    }

    /// Returns `Ok(())` if the active embedding policy permits `kind`, or a
    /// host-unavailable error message naming `capability` if denied.
    #[inline]
    pub fn require(kind: u8, capability: &str) -> Result<(), String> {
        match policy(kind) {
            Policy::Denied => Err(format!(
                "host capability `{capability}` is denied by embedding sysop policy"
            )),
            Policy::Native | Policy::HostDelegated => Ok(()),
        }
    }
}

/// Makes the native function that is running raise a BAML `UserPanic` with
/// `message` when it returns, without unwinding (essential on wasm32 where Rust
/// panics abort the module).
pub fn defer_panic(message: impl Into<String>) {
    let msg = message.into();
    // SAFETY: `bex2_runtime` stores the thread-local deferred panic message.
    unsafe { ffi::baml_native_rt_set_deferred_panic(0, msg.as_ptr(), msg.len()) };
}

/// Makes the native function that is running raise a BAML `AllocFailure` panic
/// with `message` when it returns, without unwinding.
pub fn defer_alloc_failure(message: impl Into<String>) {
    let msg = message.into();
    // SAFETY: `bex2_runtime` stores the thread-local deferred panic message.
    unsafe { ffi::baml_native_rt_set_deferred_panic(1, msg.as_ptr(), msg.len()) };
}

/// Takes any pending deferred panic `(is_alloc_failure, message)` without throwing.
/// Exposed primarily for unit tests.
pub fn take_deferred_panic() -> Option<(bool, String)> {
    unsafe extern "C" fn capture(user_data: *mut c_void, kind: u8, ptr: *const u8, len: usize) {
        let slot = unsafe { &mut *user_data.cast::<Option<(bool, String)>>() };
        let bytes = if len == 0 || ptr.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(ptr, len) }
        };
        *slot = Some((kind == 1, String::from_utf8_lossy(bytes).into_owned()));
    }
    let mut out: Option<(bool, String)> = None;
    let present = unsafe {
        ffi::baml_native_rt_take_deferred_panic(
            std::ptr::from_mut(&mut out).cast::<c_void>(),
            capture,
        )
    };
    if present != 0 { out } else { None }
}

#[inline]
fn current_poll_ctx() -> *mut BamlCtx {
    // SAFETY: `bex2_runtime` owns the process-wide TLS poll-ctx slot.
    unsafe { ffi::baml_native_rt_get_poll_ctx().cast::<BamlCtx>() }
}

struct PollCtxGuard(*mut BamlCtx);

impl PollCtxGuard {
    #[inline]
    fn enter(ctx: *mut BamlCtx) -> Self {
        // SAFETY: `bex2_runtime` owns the process-wide TLS poll-ctx slot.
        let prev = unsafe { ffi::baml_native_rt_swap_poll_ctx(ctx.cast::<c_void>()) };
        Self(prev.cast::<BamlCtx>())
    }
}

impl Drop for PollCtxGuard {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: Restores previous poll context.
        unsafe {
            let _ = ffi::baml_native_rt_swap_poll_ctx(self.0.cast::<c_void>());
        }
    }
}

/// Returns `true` if the current BAML task executing on this worker has been
/// cancelled (valid inside any `//rust:async` or `//rust:allow_object_writes + //rust:async` poll;
/// returns `false` outside an active BAML worker poll).
#[inline]
pub fn is_cancelled() -> bool {
    let ctx = current_poll_ctx();
    if ctx.is_null() {
        false
    } else {
        unsafe { ffi::baml_native_rt_task_is_cancelled(ctx) != 0 }
    }
}

/// Opaque runtime/worker context pointer passed across the BEP-092 C ABI (`*mut OSWorker`).
#[doc(hidden)]
#[repr(C)]
pub struct BamlCtx {
    _private: [u8; 0],
}

/// Zero-copy, race-free, `Send + Sync + 'static` lease on a BAML `uint8array`
/// (`BytesObject`) backing buffer.
///
/// Cloning the underlying `ThinArc<[u8]>` under the `BytesObject`'s header
/// `LOCKED` bit pins its strong count to `>= 2`, forcing any concurrent BAML
/// mutator to copy-on-write into a fresh buffer instead of mutating these bytes
/// in place.
#[derive(Clone, Default)]
pub struct BamlBytes(Option<bex2_heap_types::ThinArc<[u8]>>);

impl BamlBytes {
    #[inline]
    pub const fn empty() -> Self {
        Self(None)
    }

    #[inline]
    pub fn from_slice(bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            Self::empty()
        } else {
            Self(Some(bex2_heap_types::ThinArc::<[u8]>::from(bytes)))
        }
    }

    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        self.0.as_deref().unwrap_or(&[])
    }
}

macro_rules! impl_slice_lease {
    (
        $ty:ident,
        slice: $slice:ty,
        owned: $owned:ty,
        as_slice: $as_slice:ident,
        from_slice: $from_slice:ident,
        owned_as_slice: $owned_as_slice:ident,
        serde_ser: $serde_ser:ident
    ) => {
        impl Deref for $ty {
            type Target = $slice;

            #[inline]
            fn deref(&self) -> &$slice {
                self.$as_slice()
            }
        }

        impl AsRef<$slice> for $ty {
            #[inline]
            fn as_ref(&self) -> &$slice {
                self.$as_slice()
            }
        }

        impl Borrow<$slice> for $ty {
            #[inline]
            fn borrow(&self) -> &$slice {
                self.$as_slice()
            }
        }

        impl fmt::Debug for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(self.$as_slice(), f)
            }
        }

        impl PartialEq for $ty {
            #[inline]
            fn eq(&self, other: &Self) -> bool {
                self.$as_slice() == other.$as_slice()
            }
        }

        impl Eq for $ty {}

        impl PartialOrd for $ty {
            #[inline]
            fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
                Some(self.cmp(other))
            }
        }

        impl Ord for $ty {
            #[inline]
            fn cmp(&self, other: &Self) -> CmpOrdering {
                self.$as_slice().cmp(other.$as_slice())
            }
        }

        impl Hash for $ty {
            #[inline]
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.$as_slice().hash(state);
            }
        }

        impl PartialEq<$slice> for $ty {
            #[inline]
            fn eq(&self, other: &$slice) -> bool {
                self.$as_slice() == other
            }
        }

        impl PartialEq<&$slice> for $ty {
            #[inline]
            fn eq(&self, other: &&$slice) -> bool {
                self.$as_slice() == *other
            }
        }

        impl PartialEq<$owned> for $ty {
            #[inline]
            fn eq(&self, other: &$owned) -> bool {
                self.$as_slice() == other.$owned_as_slice()
            }
        }

        impl From<$ty> for $owned {
            #[inline]
            fn from(lease: $ty) -> Self {
                lease.$as_slice().to_owned()
            }
        }

        impl From<&$slice> for $ty {
            #[inline]
            fn from(s: &$slice) -> Self {
                Self::$from_slice(s)
            }
        }

        impl From<$owned> for $ty {
            #[inline]
            fn from(s: $owned) -> Self {
                Self::$from_slice(&s)
            }
        }

        #[cfg(feature = "serde")]
        impl serde::Serialize for $ty {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.$serde_ser(self.$as_slice())
            }
        }

        #[cfg(feature = "serde")]
        impl<'de> serde::Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let owned = <$owned>::deserialize(deserializer)?;
                Ok(Self::from(owned))
            }
        }
    };
}

impl_slice_lease!(
    BamlBytes,
    slice: [u8],
    owned: Vec<u8>,
    as_slice: as_slice,
    from_slice: from_slice,
    owned_as_slice: as_slice,
    serde_ser: serialize_bytes
);

#[derive(Clone)]
enum StrLeaseRepr {
    Inline {
        len: u8,
        buf: [u8; 29],
    },
    Full(bex2_heap_types::SharedStr),
    Slice {
        text: bex2_heap_types::SharedStr,
        start: u32,
        len: u32,
    },
}

/// Stack-inline (`<= 29` bytes) or refcounted UTF-8 string lease
/// used by `OwnedSync` / `OwnedAsync` glue (`NB-86`).
///
/// Always 32 bytes on 64-bit targets, `Send + Sync + 'static`, with zero heap
/// allocation for `SmallStringObject` values and a single atomic increment for
/// heap `StringObject` / `StringSliceObject` values.
#[derive(Clone)]
pub struct BamlStr(StrLeaseRepr);

/// Names that the standard library crates use.
#[doc(hidden)]
pub type SmallStr = BamlStr;
#[doc(hidden)]
pub type BytesLease = BamlBytes;

const _: () = assert!(size_of::<BamlStr>() == 32);

impl Default for BamlStr {
    #[inline]
    fn default() -> Self {
        Self::empty()
    }
}

impl BamlStr {
    #[inline]
    pub const fn empty() -> Self {
        Self(StrLeaseRepr::Inline {
            len: 0,
            buf: [0; 29],
        })
    }

    #[inline]
    pub fn from_str_slice(s: &str) -> Self {
        if s.len() <= 29 {
            let mut buf = [0u8; 29];
            buf[..s.len()].copy_from_slice(s.as_bytes());
            #[allow(clippy::cast_possible_truncation)]
            Self(StrLeaseRepr::Inline {
                len: s.len() as u8,
                buf,
            })
        } else {
            Self(StrLeaseRepr::Full(bex2_heap_types::SharedStr::from(s)))
        }
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            StrLeaseRepr::Inline { len, buf } => {
                let n = usize::from(*len).min(buf.len());
                // SAFETY: `StrLeaseRepr::Inline` is private and only constructed
                // from validated UTF-8 `SmallStringObject` bytes or `BamlStr::empty()`.
                unsafe { std::str::from_utf8_unchecked(&buf[..n]) }
            }
            StrLeaseRepr::Full(shared) => shared.as_ref(),
            StrLeaseRepr::Slice { text, start, len } => {
                let s = *start as usize;
                let e = s.saturating_add(*len as usize);
                text.get(s..e)
                    .expect("invalid StringSliceObject UTF-8 bounds")
            }
        }
    }
}

impl_slice_lease!(
    BamlStr,
    slice: str,
    owned: String,
    as_slice: as_str,
    from_slice: from_str_slice,
    owned_as_slice: as_str,
    serde_ser: serialize_str
);

impl AsRef<[u8]> for BamlStr {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_str().as_bytes()
    }
}

impl fmt::Display for BamlStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

/// Statically binds a Rust struct to its generated BAML `rust class` marker type.
pub trait RustClassBacking: Send + Sync + 'static {
    type Marker: ?Sized;
}

/// The Rust value of a `rust class` instance that one native crate makes and
/// another reads.
///
/// Each standard library crate is linked as a static library of its own, so
/// a type that one of them defines is not a type another can name, and a
/// crate cannot depend on another without linking its `extern "C"` glue
/// twice. A value that crosses between two of them is a `Shared<T, M>`
/// instead: `T` is a type of a crate both depend on, and `M` the class's
/// marker. Reading it checks its type like that of any `rust class` value.
pub struct Shared<T, M: ?Sized> {
    value: T,
    _class: PhantomData<MarkerFn<M>>,
}

impl<T, M: ?Sized> Shared<T, M> {
    #[inline]
    pub const fn new(value: T) -> Self {
        Self {
            value,
            _class: PhantomData,
        }
    }

    #[inline]
    pub const fn get(&self) -> &T {
        &self.value
    }
}

impl<T: Send + Sync + 'static, M: ?Sized + 'static> RustClassBacking for Shared<T, M> {
    type Marker = M;
}

type MarkerFn<M> = fn() -> *const M;
type MapMarkerFn<K, V> = fn() -> (*const K, *const V);
type InvariantLifetime<'s> = fn(&'s ()) -> &'s ();

// ── Marker ZSTs (BEP-092) ────────────────────────────────────────────────────

/// Marker for BAML `string`.
pub struct Str;

/// Marker for BAML `uint8array`.
pub struct Bytes;

/// Marker for BAML `bigint`.
pub struct Bigint;

/// Marker for dynamic / union / interface / type-parameter / `unknown` / `json` values.
pub struct Any;

/// Marker for BAML `T[]`.
pub struct Array<M: ?Sized>(PhantomData<MarkerFn<M>>);

/// Marker for BAML `map<K, V>`.
pub struct Map<K: ?Sized, V: ?Sized>(PhantomData<fn() -> (*const K, *const V)>);

/// Marker for BAML function values.
pub struct Func<A: ?Sized, R: ?Sized>(PhantomData<fn() -> (*const A, *const R)>);

/// Owned arbitrary-precision integer value (little-endian two's-complement bytes).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BigInt(pub Vec<u8>);

impl BigInt {
    #[inline]
    pub fn from_i64(v: i64) -> Self {
        Self(v.to_le_bytes().to_vec())
    }

    #[inline]
    pub fn from_i128(v: i128) -> Self {
        Self(v.to_le_bytes().to_vec())
    }

    #[inline]
    pub fn as_le_bytes(&self) -> &[u8] {
        &self.0
    }

    fn to_signed_le_array<const N: usize>(&self) -> Option<[u8; N]> {
        let Some(&last) = self.0.last() else {
            return Some([0u8; N]);
        };
        let sign_byte = if (last & 0x80) != 0 { 0xffu8 } else { 0x00u8 };
        let mut buf = [sign_byte; N];
        let n = self.0.len().min(N);
        buf[..n].copy_from_slice(&self.0[..n]);
        if self.0.len() > N {
            let expected = if (buf[N - 1] & 0x80) != 0 {
                0xffu8
            } else {
                0x00u8
            };
            if self.0[N..].iter().any(|&b| b != expected) {
                return None;
            }
        }
        Some(buf)
    }

    pub fn to_i64(&self) -> Option<i64> {
        self.to_signed_le_array::<8>().map(i64::from_le_bytes)
    }

    pub fn to_i128(&self) -> Option<i128> {
        self.to_signed_le_array::<16>().map(i128::from_le_bytes)
    }
}

impl From<i64> for BigInt {
    #[inline]
    fn from(v: i64) -> Self {
        Self::from_i64(v)
    }
}

impl From<i128> for BigInt {
    #[inline]
    fn from(v: i128) -> Self {
        Self::from_i128(v)
    }
}

/// Owned representation of BAML's `baml.json` value (`null | bool | int | float | bigint | string | json[] | map<string, json>`).
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(untagged))]
pub enum Json {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    BigInt(BigInt),
    String(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

macro_rules! impl_json_accessors {
    (
        $(const $c_name:ident($c_var:ident($c_bind:ident)) -> $c_ret:ty => $c_expr:expr;)*
        $(fn $f_name:ident($f_var:ident($f_bind:ident)) -> $f_ret:ty => $f_expr:expr;)*
    ) => {
        impl Json {
            #[inline]
            pub const fn is_null(&self) -> bool {
                matches!(self, Self::Null)
            }
            $(
                #[inline]
                pub const fn $c_name(&self) -> Option<$c_ret> {
                    match self {
                        Self::$c_var($c_bind) => Some($c_expr),
                        _ => None,
                    }
                }
            )*
            $(
                #[inline]
                pub fn $f_name(&self) -> Option<$f_ret> {
                    match self {
                        Self::$f_var($f_bind) => Some($f_expr),
                        _ => None,
                    }
                }
            )*
        }
    };
}

impl_json_accessors! {
    const as_bool(Bool(b)) -> bool => *b;
    const as_i64(Int(i)) -> i64 => *i;
    const as_f64(Float(f)) -> f64 => *f;
    const as_bigint(BigInt(bi)) -> &BigInt => bi;
    const as_object(Object(map)) -> &BTreeMap<String, Json> => map;
    fn as_str(String(s)) -> &str => s.as_str();
    fn as_array(Array(arr)) -> &[Json] => arr.as_slice();
}

macro_rules! impl_json_from {
    ($($ty:ty => $variant:ident),* $(,)?) => {
        $(
            impl From<$ty> for Json {
                #[inline]
                fn from(v: $ty) -> Self {
                    Self::$variant(v)
                }
            }
        )*
    };
}

impl_json_from!(
    bool => Bool,
    i64 => Int,
    f64 => Float,
    BigInt => BigInt,
    String => String,
    Vec<Json> => Array,
    BTreeMap<String, Json> => Object,
);

impl From<&str> for Json {
    #[inline]
    fn from(v: &str) -> Self {
        Self::String(v.to_owned())
    }
}

// ── Safe Conversion Traits (Zero Raw Pointers) ───────────────────────────────

/// Safe conversion from an owned Rust value into a rooted BAML heap value.
pub trait ToBaml: Sized {
    type Marker: ?Sized;
    fn to_baml<'s>(self, gc: &mut Gc<'s>) -> Root<'s, Self::Marker>;
}

/// Safe conversion from a borrowed BAML heap value into an owned Rust value.
pub trait FromBaml: Sized {
    type Marker: ?Sized;
    fn from_baml<'a>(gc: &'a Gc<'_>, val: Ref<'a, Self::Marker>) -> Self;
}

impl<T> ToBaml for T
where
    T: __glue::__BamlOwned + __glue::__ToRawVal<BamlCtx>,
{
    type Marker = T::Marker;

    #[inline]
    fn to_baml<'s>(self, gc: &mut Gc<'s>) -> Root<'s, Self::Marker> {
        let raw = unsafe { <T as __glue::__ToRawVal<BamlCtx>>::to_raw(self, gc.ctx) };
        let slot = unsafe { ffi::baml_native_rt_push_root(gc.ctx, &raw const raw) };
        Root::from_slot(slot)
    }
}

impl<T> FromBaml for T
where
    T: __glue::__BamlFromOwned + __glue::__FromRawVal,
{
    type Marker = T::Marker;

    #[inline]
    fn from_baml<'a>(gc: &'a Gc<'_>, val: Ref<'a, Self::Marker>) -> Self {
        unsafe { <T as __glue::__FromRawVal>::from_raw(gc.ctx, val.raw) }
    }
}

// ── Sync GC Handle, Local Root, Borrowed Ref, and Builders ───────────────────

/// Synchronous GC handle (`//rust:allow_object_writes`).
///
/// `!Send + !Sync` and invariant in `'s`. Non-allocating borrows (`&'a self`)
/// yield `&'a str` / `Ref<'a, M>` / `&'a T` which statically forbid calling any
/// allocating or GC-triggering `&mut self` method while alive (`NB-84`).
pub struct Gc<'s> {
    ctx: *mut BamlCtx,
    mark: usize,
    _inv: PhantomData<*mut &'s ()>,
}

impl<'s> AsMut<Gc<'s>> for Gc<'s> {
    #[inline]
    fn as_mut(&mut self) -> &mut Gc<'s> {
        self
    }
}

impl Drop for Gc<'_> {
    #[inline]
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            unsafe { ffi::baml_native_rt_pop_roots_to(self.ctx, self.mark) };
        }
    }
}

/// Local GC root handle (`!Send + !Sync`), valid for scope `'s`.
pub struct Root<'s, M: ?Sized> {
    slot: usize,
    _marker: PhantomData<(*mut (), &'s (), MarkerFn<M>)>,
}

impl<'s, M: ?Sized> Root<'s, M> {
    #[inline]
    pub(crate) const fn from_slot(slot: usize) -> Self {
        Self {
            slot,
            _marker: PhantomData,
        }
    }

    /// Zero-cost type-erasure to `Root<'s, Any>` reusing the same root slot.
    #[inline]
    pub const fn into_any(self) -> Root<'s, Any> {
        Root {
            slot: self.slot,
            _marker: PhantomData,
        }
    }
}

impl<M: ?Sized> std::fmt::Debug for Root<'_, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Root").field("slot", &self.slot).finish()
    }
}

impl<'s, M: ?Sized> Root<'s, Array<M>> {
    /// Sets the element at `idx` in place. Returns `false` if `idx` is out of bounds
    /// (non-panicking).
    #[inline]
    #[allow(clippy::needless_pass_by_value)]
    pub fn set(&self, gc: &mut Gc<'s>, idx: usize, elem: Root<'s, M>) -> bool {
        let mut raw = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_get_root(gc.ctx, elem.slot, &raw mut raw);
            ffi::baml_native_rt_array_set(gc.ctx, self.slot, idx, &raw const raw) != 0
        }
    }

    /// Appends a rooted element to this array in place.
    #[inline]
    #[allow(clippy::needless_pass_by_value)]
    pub fn push(&self, gc: &mut Gc<'s>, elem: Root<'s, M>) {
        let mut raw = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_get_root(gc.ctx, elem.slot, &raw mut raw);
            ffi::baml_native_rt_array_push(gc.ctx, self.slot, &raw const raw);
        }
    }

    /// Allocates an owned Rust value onto the BAML heap and appends it to this array in place.
    #[inline]
    pub fn push_owned<T: ToBaml<Marker = M>>(&self, gc: &mut Gc<'s>, val: T) {
        let elem = val.to_baml(gc);
        self.push(gc, elem);
    }

    /// Pops and returns the last element as a rooted handle, or `None` if empty.
    #[inline]
    pub fn pop(&self, gc: &mut Gc<'s>) -> Option<Root<'s, M>> {
        let mut out = __glue::RawVal::NULL;
        let ok = unsafe { ffi::baml_native_rt_array_pop(gc.ctx, self.slot, &raw mut out) != 0 };
        ok.then(|| gc.push_raw(out))
    }

    /// Removes all elements from this array in place.
    #[inline]
    pub fn clear(&self, gc: &mut Gc<'s>) {
        unsafe { ffi::baml_native_rt_array_clear(gc.ctx, self.slot) };
    }
}

impl<'s, K: ?Sized, V: ?Sized> Root<'s, Map<K, V>> {
    /// Looks up `key` in this map, returning a rooted handle to the value if present.
    #[inline]
    pub fn get(&self, gc: &mut Gc<'s>, key: &Root<'s, K>) -> Option<Root<'s, V>> {
        let mut k_raw = __glue::RawVal::NULL;
        let mut out = __glue::RawVal::NULL;
        let ok = unsafe {
            ffi::baml_native_rt_get_root(gc.ctx, key.slot, &raw mut k_raw);
            ffi::baml_native_rt_map_get(gc.ctx, self.slot, &raw const k_raw, &raw mut out) != 0
        };
        ok.then(|| gc.push_raw(out))
    }

    /// Inserts or updates `(key, val)` in this map in place.
    #[inline]
    pub fn set(&self, gc: &mut Gc<'s>, key: &Root<'s, K>, val: &Root<'s, V>) {
        let mut k_raw = __glue::RawVal::NULL;
        let mut v_raw = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_get_root(gc.ctx, key.slot, &raw mut k_raw);
            ffi::baml_native_rt_get_root(gc.ctx, val.slot, &raw mut v_raw);
            ffi::baml_native_rt_map_set(gc.ctx, self.slot, &raw const k_raw, &raw const v_raw);
        }
    }

    /// Removes `key` from this map, returning the removed value if present.
    #[inline]
    pub fn remove(&self, gc: &mut Gc<'s>, key: &Root<'s, K>) -> Option<Root<'s, V>> {
        let mut k_raw = __glue::RawVal::NULL;
        let mut out = __glue::RawVal::NULL;
        let ok = unsafe {
            ffi::baml_native_rt_get_root(gc.ctx, key.slot, &raw mut k_raw);
            ffi::baml_native_rt_map_remove(gc.ctx, self.slot, &raw const k_raw, &raw mut out) != 0
        };
        ok.then(|| gc.push_raw(out))
    }

    /// Removes all entries from this map in place.
    #[inline]
    pub fn clear(&self, gc: &mut Gc<'s>) {
        unsafe { ffi::baml_native_rt_map_clear(gc.ctx, self.slot) };
    }
}

impl<'s> Root<'s, Bytes> {
    /// Reads the byte at `idx`, returning `None` if `idx` is out of bounds (non-panicking).
    #[inline]
    pub fn get(&self, gc: &Gc<'s>, idx: usize) -> Option<u8> {
        let mut out = 0u8;
        let ok =
            unsafe { ffi::baml_native_rt_bytes_get(gc.ctx, self.slot, idx, &raw mut out) != 0 };
        ok.then_some(out)
    }

    /// Sets the byte at `idx` in place (copy-on-write safe if a [`BamlBytes`] is held).
    /// Returns `false` if `idx` is out of bounds (non-panicking).
    #[inline]
    pub fn set(&self, gc: &mut Gc<'s>, idx: usize, byte: u8) -> bool {
        unsafe { ffi::baml_native_rt_bytes_set(gc.ctx, self.slot, idx, byte) != 0 }
    }

    /// Writes `bytes` starting at `offset` (copy-on-write safe if a [`BamlBytes`] is held).
    /// Returns `false` if `offset + bytes.len()` exceeds the buffer length (non-panicking).
    #[inline]
    pub fn write_at(&self, gc: &mut Gc<'s>, offset: usize, bytes: &[u8]) -> bool {
        unsafe {
            ffi::baml_native_rt_bytes_write_at(
                gc.ctx,
                self.slot,
                offset,
                bytes.as_ptr(),
                bytes.len(),
            ) != 0
        }
    }
}

/// Non-escaping borrowed view of a BAML heap value (`Copy`, `!Send`, `!Sync`),
/// tied to `&'a Gc`.
pub struct Ref<'a, M: ?Sized> {
    raw: __glue::RawVal,
    _marker: PhantomData<(&'a (), *mut (), MarkerFn<M>)>,
}

impl<M: ?Sized> Copy for Ref<'_, M> {}

impl<M: ?Sized> Clone for Ref<'_, M> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a, M: ?Sized> Ref<'a, M> {
    #[inline]
    pub(crate) const fn from_raw(raw: __glue::RawVal) -> Self {
        Self {
            raw,
            _marker: PhantomData,
        }
    }

    /// Type-erases this borrowed view to `Ref<'a, Any>`.
    #[inline]
    pub const fn into_any(self) -> Ref<'a, Any> {
        Ref {
            raw: self.raw,
            _marker: PhantomData,
        }
    }

    /// Reads field `idx` of a BAML class instance as a borrowed `Ref<'a, Any>`.
    #[inline]
    pub fn instance_field(self, idx: usize) -> Ref<'a, Any> {
        Ref::from_raw(unsafe { __glue::instance_get_field(self.raw, idx) })
    }

    /// Shares the Rust value behind an instance of a `rust class`.
    #[inline]
    pub fn rust_arc<T: RustClassBacking<Marker = M>>(self) -> Arc<T> {
        // SAFETY: A `Ref` to `T::Marker` is an instance of the class `T` backs.
        unsafe { __glue::share_rust_class::<T>(self.raw) }
    }
}

/// Safe dynamic classification of a borrowed BAML value (`Ref<'a, Any>`).
pub enum ValueKind<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'a str),
    Bytes(BamlBytes),
    Bigint(Ref<'a, Bigint>),
    Array(Ref<'a, Array<Any>>),
    Map(Ref<'a, Map<Any, Any>>),
    Tuple(Ref<'a, Any>),
    Instance(Ref<'a, Any>),
    EnumVariant(i64),
    Func,
    Type,
    Other,
}

impl<'a> Ref<'a, Any> {
    /// Classifies this value safely without exposing raw heap layouts.
    #[inline]
    pub fn kind(self) -> ValueKind<'a> {
        use bex2_heap_types::ObjectLayout;
        if self.raw.is_null() {
            return ValueKind::Null;
        }
        if let Some(b) = self.raw.as_boolean() {
            return ValueKind::Bool(b);
        }
        if let Some(i) = self.raw.as_int() {
            return ValueKind::Int(i);
        }
        if let Some(f) = self.raw.as_float() {
            return ValueKind::Float(f);
        }
        match __glue::value_layout(self.raw) {
            Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice) => {
                ValueKind::Str(unsafe { __glue::borrow_str(self.raw) })
            }
            Some(ObjectLayout::Bytes) => {
                ValueKind::Bytes(unsafe { __glue::borrow_bytes(self.raw) })
            }
            Some(ObjectLayout::BigInt) => ValueKind::Bigint(Ref::from_raw(self.raw)),
            Some(ObjectLayout::Array) => ValueKind::Array(Ref::from_raw(self.raw)),
            Some(ObjectLayout::Map) => ValueKind::Map(Ref::from_raw(self.raw)),
            Some(ObjectLayout::Tuple) => ValueKind::Tuple(self),
            Some(ObjectLayout::Instance) => ValueKind::Instance(self),
            Some(ObjectLayout::EnumVariant) => {
                ValueKind::EnumVariant(unsafe { __glue::enum_discriminant(self.raw) })
            }
            Some(
                ObjectLayout::RawFunction
                | ObjectLayout::Closure
                | ObjectLayout::BoundMethod
                | ObjectLayout::RealizedFunction
                | ObjectLayout::HostClosure,
            ) => ValueKind::Func,
            Some(ObjectLayout::Type) => ValueKind::Type,
            _ => ValueKind::Other,
        }
    }

    #[inline]
    pub fn is_null(self) -> bool {
        self.raw.is_null()
    }

    #[inline]
    pub fn as_bool(self) -> Option<bool> {
        self.raw.as_boolean()
    }

    #[inline]
    pub fn as_int(self) -> Option<i64> {
        self.raw.as_int()
    }

    #[inline]
    pub fn as_float(self) -> Option<f64> {
        self.raw.as_float()
    }

    #[inline]
    pub fn as_str(self) -> Option<&'a str> {
        use bex2_heap_types::ObjectLayout;
        match __glue::value_layout(self.raw) {
            Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice) => {
                Some(unsafe { __glue::borrow_str(self.raw) })
            }
            _ => None,
        }
    }

    #[inline]
    pub fn as_bytes(self) -> Option<BamlBytes> {
        if __glue::value_layout(self.raw) == Some(bex2_heap_types::ObjectLayout::Bytes) {
            Some(unsafe { __glue::borrow_bytes(self.raw) })
        } else {
            None
        }
    }

    #[inline]
    pub fn as_bigint_le_bytes(self) -> Option<Vec<u8>> {
        if self.raw.as_int().is_some()
            || __glue::value_layout(self.raw) == Some(bex2_heap_types::ObjectLayout::BigInt)
        {
            Some(unsafe { __glue::read_bigint_le_bytes(self.raw) })
        } else {
            None
        }
    }

    #[inline]
    pub fn as_array(self) -> Option<Ref<'a, Array<Any>>> {
        (__glue::value_layout(self.raw) == Some(bex2_heap_types::ObjectLayout::Array))
            .then_some(Ref::from_raw(self.raw))
    }

    #[inline]
    pub fn as_map(self) -> Option<Ref<'a, Map<Any, Any>>> {
        (__glue::value_layout(self.raw) == Some(bex2_heap_types::ObjectLayout::Map))
            .then_some(Ref::from_raw(self.raw))
    }

    #[inline]
    pub fn tuple_len(self) -> Option<usize> {
        (__glue::value_layout(self.raw) == Some(bex2_heap_types::ObjectLayout::Tuple))
            .then(|| unsafe { __glue::tuple_len(self.raw) })
    }

    #[inline]
    pub fn tuple_get(self, idx: usize) -> Option<Ref<'a, Any>> {
        (__glue::value_layout(self.raw) == Some(bex2_heap_types::ObjectLayout::Tuple))
            .then(|| unsafe { __glue::tuple_get_opt(self.raw, idx) })
            .flatten()
            .map(Ref::from_raw)
    }

    /// Returns `(package_name, namespace_path, class_name)` if this value is a
    /// BAML class instance (`InstanceObject`).
    #[inline]
    pub fn instance_class_info(self) -> Option<(&'a str, Option<&'a str>, &'a str)> {
        unsafe { __glue::instance_class_info(self.raw) }
    }

    /// Returns the heap object's current address (for cycle detection within a
    /// non-allocating `&Gc` traversal) or `None` for immediates.
    #[inline]
    pub fn identity_addr(self) -> Option<usize> {
        self.raw.as_ptr().map(|p| p.addr().as_ptr() as usize)
    }
}

impl<'a> Ref<'a, Str> {
    #[inline]
    pub fn as_str(self) -> &'a str {
        unsafe { __glue::borrow_str(self.raw) }
    }
}

impl Ref<'_, Bytes> {
    #[inline]
    pub fn as_bytes(self) -> BamlBytes {
        unsafe { __glue::borrow_bytes(self.raw) }
    }
}

impl Ref<'_, Bigint> {
    #[inline]
    pub fn le_bytes(self) -> Vec<u8> {
        unsafe { __glue::read_bigint_le_bytes(self.raw) }
    }
}

impl<'a, M: ?Sized> Ref<'a, Array<M>> {
    #[inline]
    pub fn len(self) -> usize {
        unsafe { __glue::array_len(self.raw) }
    }

    #[inline]
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn get(self, idx: usize) -> Option<Ref<'a, M>> {
        unsafe { __glue::array_get(self.raw, idx) }.map(Ref::from_raw)
    }
}

impl<'a, K: ?Sized, V: ?Sized> Ref<'a, Map<K, V>> {
    #[inline]
    pub fn len(self) -> usize {
        unsafe { __glue::map_len(self.raw) }
    }

    #[inline]
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// The entries of the map in insertion order.
    pub fn entries(self) -> impl Iterator<Item = (Ref<'a, K>, Ref<'a, V>)> {
        unsafe { __glue::map_entries(self.raw) }
            .map(|(k, v, _hash)| (Ref::from_raw(k), Ref::from_raw(v)))
    }
}

/// Incremental GC-rooted BAML array builder (`!Send + !Sync`) supporting O(1)
/// root overhead inside nested `gc.try_scoped_unit` loops (`NB-92`).
pub struct ArrayBuilder<'s, M: ?Sized> {
    slot: usize,
    _marker: PhantomData<(*mut (), &'s (), MarkerFn<M>)>,
}

impl<'s, M: ?Sized> ArrayBuilder<'s, M> {
    /// Appends a rooted element from `gc` (which may be a nested sub-scope).
    #[inline]
    #[allow(clippy::needless_pass_by_value)]
    pub fn push(&mut self, gc: &mut Gc<'_>, elem: Root<'_, M>) {
        let mut raw = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_get_root(gc.ctx, elem.slot, &raw mut raw);
            ffi::baml_native_rt_array_push(gc.ctx, self.slot, &raw const raw);
        }
    }

    /// Consumes this builder and returns the finished rooted array with zero
    /// additional root allocation.
    #[inline]
    pub const fn finish(self) -> Root<'s, Array<M>> {
        Root::from_slot(self.slot)
    }
}

/// Incremental GC-rooted BAML map builder (`!Send + !Sync`) supporting O(1)
/// root overhead inside nested `gc.try_scoped_unit` loops (`NB-92`).
pub struct MapBuilder<'s, K: ?Sized, V: ?Sized> {
    slot: usize,
    _marker: PhantomData<(*mut (), &'s (), MapMarkerFn<K, V>)>,
}

impl<'s, K: ?Sized, V: ?Sized> MapBuilder<'s, K, V> {
    /// Inserts a rooted `(key, value)` pair from `gc` (which may be a nested sub-scope).
    #[inline]
    #[allow(clippy::needless_pass_by_value)]
    pub fn insert(&mut self, gc: &mut Gc<'_>, key: Root<'_, K>, val: Root<'_, V>) {
        let mut k_raw = __glue::RawVal::NULL;
        let mut v_raw = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_get_root(gc.ctx, key.slot, &raw mut k_raw);
            ffi::baml_native_rt_get_root(gc.ctx, val.slot, &raw mut v_raw);
            ffi::baml_native_rt_map_set(gc.ctx, self.slot, &raw const k_raw, &raw const v_raw);
        }
    }

    /// Consumes this builder and returns the finished rooted map with zero
    /// additional root allocation.
    #[inline]
    pub const fn finish(self) -> Root<'s, Map<K, V>> {
        Root::from_slot(self.slot)
    }
}

impl<'s> Gc<'s> {
    #[inline]
    fn get_root_raw<M: ?Sized>(&self, root: &Root<'s, M>) -> __glue::RawVal {
        let mut out = __glue::RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(self.ctx, root.slot, &raw mut out) };
        out
    }

    #[inline]
    fn push_raw<M: ?Sized>(&mut self, val: __glue::RawVal) -> Root<'s, M> {
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx, &raw const val) };
        Root::from_slot(slot)
    }

    /// Returns the number of root slots currently pushed within this `Gc` handle.
    #[inline]
    pub fn root_count(&self) -> usize {
        let cur = unsafe { ffi::baml_native_rt_root_mark(self.ctx) };
        cur.saturating_sub(self.mark)
    }

    // ── Non-allocating borrows (&'a self) ────────────────────────────────────

    #[inline]
    pub fn as_ref<'a, M: ?Sized>(&'a self, root: &Root<'s, M>) -> Ref<'a, M> {
        Ref::from_raw(self.get_root_raw(root))
    }

    #[inline]
    pub fn str<'a>(&'a self, root: &Root<'s, Str>) -> &'a str {
        unsafe { __glue::borrow_str(self.get_root_raw(root)) }
    }

    #[inline]
    pub fn str_byte_len(&self, root: &Root<'s, Str>) -> usize {
        unsafe { __glue::str_byte_len(self.get_root_raw(root)) }
    }

    #[inline]
    pub fn bytes(&self, root: &Root<'s, Bytes>) -> BamlBytes {
        unsafe { __glue::borrow_bytes(self.get_root_raw(root)) }
    }

    #[inline]
    pub fn bytes_len(&self, root: &Root<'s, Bytes>) -> usize {
        self.bytes(root).len()
    }

    #[inline]
    pub fn bigint_le_bytes(&self, root: &Root<'s, Bigint>) -> Vec<u8> {
        unsafe { __glue::read_bigint_le_bytes(self.get_root_raw(root)) }
    }

    #[inline]
    pub fn array_len<M: ?Sized>(&self, root: &Root<'s, Array<M>>) -> usize {
        unsafe { __glue::array_len(self.get_root_raw(root)) }
    }

    #[inline]
    pub fn array_get<'a, M: ?Sized>(
        &'a self,
        root: &Root<'s, Array<M>>,
        idx: usize,
    ) -> Option<Ref<'a, M>> {
        unsafe { __glue::array_get(self.get_root_raw(root), idx) }.map(Ref::from_raw)
    }

    #[inline]
    pub fn map_len<K: ?Sized, V: ?Sized>(&self, root: &Root<'s, Map<K, V>>) -> usize {
        unsafe { __glue::map_len(self.get_root_raw(root)) }
    }

    #[inline]
    pub fn rust_ref<'a, T: RustClassBacking>(&'a self, root: &Root<'s, T::Marker>) -> &'a T {
        unsafe { __glue::borrow_rust_class::<T>(self.get_root_raw(root)) }
    }

    #[inline]
    pub fn rust_arc<T: RustClassBacking>(&self, root: &Root<'s, T::Marker>) -> Arc<T> {
        unsafe { __glue::share_rust_class::<T>(self.get_root_raw(root)) }
    }

    #[inline]
    pub fn to_owned<T: FromBaml>(&self, root: &Root<'s, T::Marker>) -> T {
        T::from_baml(self, self.as_ref(root))
    }

    #[inline]
    pub fn decode_ref<T: FromBaml>(&self, val: Ref<'_, T::Marker>) -> T {
        T::from_baml(self, val)
    }

    // ── Allocating / mutating operations (&mut self) ─────────────────────────

    #[inline]
    pub fn alloc_str(&mut self, s: &str) -> Root<'s, Str> {
        let mut out = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_string(self.ctx, s.as_ptr(), s.len(), &raw mut out);
        }
        self.push_raw(out)
    }

    #[inline]
    pub fn alloc_bytes(&mut self, bytes: &[u8]) -> Root<'s, Bytes> {
        let mut out = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_bytes(self.ctx, bytes.as_ptr(), bytes.len(), &raw mut out);
        }
        self.push_raw(out)
    }

    #[inline]
    pub fn alloc_bytes_zeroed(&mut self, len: usize) -> Root<'s, Bytes> {
        let raw = unsafe { __glue::alloc_bytes_zeroed_raw(self.ctx, len) };
        self.push_raw(raw)
    }

    #[inline]
    pub fn int(&mut self, v: i64) -> Root<'s, i64> {
        self.push_raw(__glue::RawVal::int(v))
    }

    #[inline]
    pub fn float(&mut self, v: f64) -> Root<'s, f64> {
        self.push_raw(__glue::RawVal::float(v))
    }

    #[inline]
    pub fn bool(&mut self, v: bool) -> Root<'s, bool> {
        self.push_raw(__glue::RawVal::boolean(v))
    }

    /// Returns `true` if the active BAML task on this worker has been cancelled.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        unsafe { ffi::baml_native_rt_task_is_cancelled(self.ctx) != 0 }
    }

    #[inline]
    pub fn alloc_bigint(&mut self, signed_le_bytes: &[u8]) -> Root<'s, Bigint> {
        let mut out = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_bigint(
                self.ctx,
                signed_le_bytes.as_ptr(),
                signed_le_bytes.len(),
                &raw mut out,
            );
        }
        self.push_raw(out)
    }

    #[inline]
    pub fn alloc_owned<T: ToBaml>(&mut self, val: T) -> Root<'s, T::Marker> {
        val.to_baml(self)
    }

    #[inline]
    pub fn alloc_null(&mut self) -> Root<'s, Any> {
        self.push_raw(__glue::RawVal::NULL)
    }

    #[inline]
    pub fn alloc_bool(&mut self, b: bool) -> Root<'s, Any> {
        self.push_raw(__glue::RawVal::boolean(b))
    }

    #[inline]
    pub fn alloc_int(&mut self, i: i64) -> Root<'s, Any> {
        self.push_raw(__glue::RawVal::int(i))
    }

    #[inline]
    pub fn alloc_float(&mut self, f: f64) -> Root<'s, Any> {
        self.push_raw(__glue::RawVal::float(f))
    }

    #[inline]
    pub fn alloc_tuple(&mut self, elems: &[&Root<'s, Any>]) -> Root<'s, Any> {
        let raws: Vec<__glue::RawVal> = elems.iter().map(|r| self.get_root_raw(r)).collect();
        let mut out = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_typed_tuple(
                self.ctx,
                std::ptr::null(),
                raws.as_ptr(),
                raws.len(),
                &raw mut out,
            );
        }
        self.push_raw(out)
    }

    /// Allocates an [`ArrayBuilder`] tagged with the runtime BAML element type for `M`
    /// (or `unknown` when `M` is [`Any`]).
    #[inline]
    pub fn array_builder<M: __glue::__BamlMarkerType + ?Sized>(
        &mut self,
        cap: usize,
    ) -> ArrayBuilder<'s, M> {
        let elem_ty = unsafe { M::marker_baml_type(self.ctx) };
        let mut out = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_array_new_typed(self.ctx, &raw const elem_ty, cap, &raw mut out);
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx, &raw const out) };
        ArrayBuilder {
            slot,
            _marker: PhantomData,
        }
    }

    /// Allocates an [`ArrayBuilder`] tagged with the runtime `baml.json.json`
    /// element type so `reflect.Type.of_value` and `is` checks observe `baml.json.json[]`.
    #[inline]
    pub fn json_array_builder(&mut self, cap: usize) -> ArrayBuilder<'s, Any> {
        let elem_ty = unsafe { __glue::type_prim(self.ctx, __glue::PRIM_JSON) };
        let mut out = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_array_new_typed(self.ctx, &raw const elem_ty, cap, &raw mut out);
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx, &raw const out) };
        ArrayBuilder {
            slot,
            _marker: PhantomData,
        }
    }

    /// Allocates an [`ArrayBuilder`] tagged with the runtime `baml.toml.Item`
    /// element type so `reflect.Type.of_value` and `is` checks observe `baml.toml.Item[]`.
    #[inline]
    pub fn toml_array_builder(&mut self, cap: usize) -> ArrayBuilder<'s, Any> {
        let elem_ty = unsafe { __glue::type_prim(self.ctx, __glue::PRIM_TOML_ITEM) };
        let mut out = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_array_new_typed(self.ctx, &raw const elem_ty, cap, &raw mut out);
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx, &raw const out) };
        ArrayBuilder {
            slot,
            _marker: PhantomData,
        }
    }

    /// Allocates a [`MapBuilder`] tagged with the runtime BAML key/value types for `(K, V)`
    /// (or `unknown` for [`Any`]).
    #[inline]
    pub fn map_builder<
        K: __glue::__BamlMarkerType + ?Sized,
        V: __glue::__BamlMarkerType + ?Sized,
    >(
        &mut self,
        cap: usize,
    ) -> MapBuilder<'s, K, V> {
        let mut out = __glue::RawVal::NULL;
        {
            let _root_guard = unsafe { __glue::RootMarkGuard::enter(self.ctx) };
            let sk = unsafe { __glue::push_root_raw(self.ctx, K::marker_baml_type(self.ctx)) };
            let sv = unsafe { __glue::push_root_raw(self.ctx, V::marker_baml_type(self.ctx)) };
            let key_ty = unsafe { __glue::get_root_raw(self.ctx, sk) };
            let val_ty = unsafe { __glue::get_root_raw(self.ctx, sv) };
            unsafe {
                ffi::baml_native_rt_map_new_typed(
                    self.ctx,
                    &raw const key_ty,
                    &raw const val_ty,
                    cap,
                    &raw mut out,
                );
            }
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx, &raw const out) };
        MapBuilder {
            slot,
            _marker: PhantomData,
        }
    }

    /// Allocates a [`MapBuilder`] tagged with runtime types `(string, baml.json.json)`
    /// so `reflect.Type.of_value`, `is`, and `_entry_at` observe `map<string, baml.json.json>`.
    #[inline]
    pub fn json_map_builder(&mut self, cap: usize) -> MapBuilder<'s, Str, Any> {
        let key_ty = unsafe { __glue::type_prim(self.ctx, __glue::PRIM_STRING) };
        let val_ty = unsafe { __glue::type_prim(self.ctx, __glue::PRIM_JSON) };
        let mut out = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_map_new_typed(
                self.ctx,
                &raw const key_ty,
                &raw const val_ty,
                cap,
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx, &raw const out) };
        MapBuilder {
            slot,
            _marker: PhantomData,
        }
    }

    /// Allocates a [`MapBuilder`] tagged with runtime types `(string, baml.toml.Item)`
    /// so `reflect.Type.of_value`, `is`, and `_entry_at` observe `map<string, baml.toml.Item>`.
    #[inline]
    pub fn toml_map_builder(&mut self, cap: usize) -> MapBuilder<'s, Str, Any> {
        let key_ty = unsafe { __glue::type_prim(self.ctx, __glue::PRIM_STRING) };
        let val_ty = unsafe { __glue::type_prim(self.ctx, __glue::PRIM_TOML_ITEM) };
        let mut out = __glue::RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_map_new_typed(
                self.ctx,
                &raw const key_ty,
                &raw const val_ty,
                cap,
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx, &raw const out) };
        MapBuilder {
            slot,
            _marker: PhantomData,
        }
    }

    /// Detaches the current worker into `SAFEPOINT_IN_NATIVE` for blocking or
    /// CPU-heavy work so concurrent Stop-The-World GC can proceed without
    /// waiting (`NB-86`). Re-enters `RUNNING` unconditionally on return/unwind.
    #[inline]
    pub fn detach<R>(&mut self, f: impl FnOnce() -> R) -> R {
        let _guard = unsafe { __glue::NativeGuard::enter(self.ctx) };
        f()
    }

    /// Runs `f` in a nested GC root scope, preserving only the returned root in
    /// the outer scope (`NB-92`).
    #[inline]
    pub fn scoped<M: ?Sized>(
        &mut self,
        f: impl for<'sub> FnOnce(&mut Gc<'sub>) -> Root<'sub, M>,
    ) -> Root<'s, M> {
        let null = __glue::RawVal::NULL;
        let out_slot = unsafe { ffi::baml_native_rt_push_root(self.ctx, &raw const null) };
        let sub_mark = unsafe { ffi::baml_native_rt_root_mark(self.ctx) };
        let mut sub = Gc {
            ctx: self.ctx,
            mark: sub_mark,
            _inv: PhantomData,
        };
        let res = f(&mut sub);
        let mut val = __glue::RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(self.ctx, res.slot, &raw mut val) };
        drop(sub);
        unsafe { ffi::baml_native_rt_set_root(self.ctx, out_slot, &raw const val) };
        Root::from_slot(out_slot)
    }

    /// Runs fallible work in a nested GC root scope and reclaims every
    /// temporary root on exit (`NB-92`). Ideal with [`ArrayBuilder`]/[`MapBuilder`].
    #[inline]
    pub fn try_scoped_unit<E>(
        &mut self,
        f: impl for<'sub> FnOnce(&mut Gc<'sub>) -> Result<(), E>,
    ) -> Result<(), E> {
        let sub_mark = unsafe { ffi::baml_native_rt_root_mark(self.ctx) };
        let mut sub = Gc {
            ctx: self.ctx,
            mark: sub_mark,
            _inv: PhantomData,
        };
        f(&mut sub)
    }

    /// Returns the CLI `argv` snapshot configured on the current worker's
    /// `Runtime` (falling back to `std::env::args()` when unset).
    pub fn argv(&self) -> Vec<String> {
        runtime_argv_for_ctx(self.ctx)
    }
}

// ── Async GC Context, AsyncRoot, AsyncType, AsyncGc ──────────────────────────

struct ExitNativeGuard {
    ctx: *mut BamlCtx,
}

impl ExitNativeGuard {
    #[inline]
    fn enter(ctx: *mut BamlCtx) -> Self {
        unsafe { ffi::baml_native_rt_exit_native(ctx) };
        Self { ctx }
    }
}

impl Drop for ExitNativeGuard {
    #[inline]
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            unsafe { ffi::baml_native_rt_enter_native(self.ctx) };
        }
    }
}

/// Async GC context (`//rust:allow_object_writes` + `//rust:async`).
///
/// `Send`, `!Sync`, and invariant in `'s`. Async bodies execute in
/// `SAFEPOINT_IN_NATIVE` and enter `RUNNING` exclusively through synchronous
/// [`AsyncCx::with_gc`] closures (`NB-82`, `NB-85`).
pub struct AsyncCx<'s> {
    op_ptr: usize,
    _inv: PhantomData<(Cell<()>, InvariantLifetime<'s>)>,
}

/// Task-owned GC root surviving `.await` points and work-stealing (`Send + Sync`).
pub struct AsyncRoot<'s, M: ?Sized> {
    slot: u32,
    _marker: PhantomData<(&'s (), MarkerFn<M>)>,
}

impl<'s, M: ?Sized> AsyncRoot<'s, M> {
    #[inline]
    pub(crate) const fn from_slot(slot: u32) -> Self {
        Self {
            slot,
            _marker: PhantomData,
        }
    }

    /// Zero-cost type-erasure to `AsyncRoot<'s, Any>` reusing the same slot.
    #[inline]
    pub const fn into_any(self) -> AsyncRoot<'s, Any> {
        AsyncRoot {
            slot: self.slot,
            _marker: PhantomData,
        }
    }
}

impl<M: ?Sized> std::fmt::Debug for AsyncRoot<'_, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsyncRoot")
            .field("slot", &self.slot)
            .finish()
    }
}

/// A call of a BAML function from an async Rust function; see [`AsyncCx::call`].
#[must_use = "a BAML call does nothing unless polled"]
pub struct AsyncCall<'s> {
    op_ptr: usize,
    func_slot: u32,
    arg_slots: Vec<u32>,
    task: Option<call::CallTask>,
    _scope: PhantomData<fn(&'s ()) -> &'s ()>,
}

impl<'s> Future for AsyncCall<'s> {
    type Output = Result<AsyncRoot<'s, Any>, AsyncRoot<'s, Any>>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        let task = match &mut this.task {
            Some(task) => task,
            None => {
                let op_ptr = this.op_ptr;
                let arg_slots = &this.arg_slots;
                // SAFETY: `func_slot` and `arg_slots` are roots of the operation
                // being polled, as `AsyncCx::call` requires of its caller, and
                // the runtime checks the arguments against the function.
                let task = unsafe {
                    call::CallTask::start(op_ptr, this.func_slot, |_ctx| {
                        arg_slots
                            .iter()
                            .map(|&slot| {
                                let mut out = __glue::RawVal::NULL;
                                ffi::baml_native_rt_async_root_get(
                                    op_ptr as *mut c_void,
                                    slot,
                                    &raw mut out,
                                );
                                out
                            })
                            .collect()
                    })
                };
                this.task.insert(task)
            }
        };
        task.poll(cx).map(|outcome| match outcome {
            call::CallOutcome::Returned(slot) => Ok(AsyncRoot::from_slot(slot)),
            call::CallOutcome::Thrown(slot) | call::CallOutcome::Cancelled(slot) => {
                Err(AsyncRoot::from_slot(slot))
            }
        })
    }
}

/// Synchronous GC handle yielded inside [`AsyncCx::with_gc`].
///
/// `!Send + !Sync`, `DerefMut<Target = Gc<'gc>>`.
pub struct AsyncGc<'s, 'gc> {
    gc: Gc<'gc>,
    op_ptr: *mut c_void,
    _brand: PhantomData<fn(&'s ()) -> &'s ()>,
}

impl<'gc> Deref for AsyncGc<'_, 'gc> {
    type Target = Gc<'gc>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.gc
    }
}

impl DerefMut for AsyncGc<'_, '_> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.gc
    }
}

impl<'gc> AsMut<Gc<'gc>> for AsyncGc<'_, 'gc> {
    #[inline]
    fn as_mut(&mut self) -> &mut Gc<'gc> {
        &mut self.gc
    }
}

impl<'s> AsyncCx<'s> {
    /// Transitions the active polling worker from `IN_NATIVE` to `RUNNING`,
    /// invokes `f` with a `!Send` [`AsyncGc<'s, 'gc>`], pops all local `'gc`
    /// roots, and restores `IN_NATIVE` unconditionally on return or unwind.
    ///
    /// # Panics
    /// If `f` polls a BAML call, because the collector could then move what
    /// `f` has borrowed. Wait for calls between uses of `with_gc`.
    #[inline]
    pub fn with_gc<R>(&mut self, f: impl for<'gc> FnOnce(&mut AsyncGc<'s, 'gc>) -> R) -> R {
        let ctx = api::polling_worker();
        // Drop order: `agc` drops FIRST (pops local roots in RUNNING),
        // then `_reenter_native` drops SECOND (re-enters IN_NATIVE).
        let _reenter_native = ExitNativeGuard::enter(ctx);
        let mark = unsafe { ffi::baml_native_rt_root_mark(ctx) };
        let mut agc = AsyncGc {
            gc: Gc {
                ctx,
                mark,
                _inv: PhantomData,
            },
            op_ptr: self.op_ptr as *mut c_void,
            _brand: PhantomData,
        };
        let _in_access = api::InAccess::enter();
        f(&mut agc)
    }

    /// Returns `true` if the current BAML task has been cancelled.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        is_cancelled()
    }

    /// Calls the BAML function in `function` with `args`, on a BAML thread of
    /// its own. The call starts when the returned future is first polled, and
    /// dropping the future cancels it.
    ///
    /// The future does not borrow `self`, so a Rust function can wait on many
    /// calls at once and still use [`with_gc`](Self::with_gc) between polls.
    /// `function` and `args` must stay rooted until the call has started, that
    /// is until the future is first polled.
    ///
    /// Resolves to `Ok` with what the function returned, or `Err` with what it
    /// threw: an error, or a panic, including `Cancelled` if its thread was
    /// cancelled. Either root belongs to this operation: release it with
    /// [`AsyncGc::release`] once read, if the function makes many calls.
    pub fn call<A: ?Sized, R: ?Sized>(
        &self,
        function: &AsyncRoot<'s, Func<A, R>>,
        args: &[&AsyncRoot<'s, Any>],
    ) -> AsyncCall<'s> {
        AsyncCall {
            op_ptr: self.op_ptr,
            func_slot: function.slot,
            arg_slots: args.iter().map(|arg| arg.slot).collect(),
            task: None,
            _scope: PhantomData,
        }
    }

    /// Spawns a Tokio-coupled async future onto the opt-in [`TokioBridge`] runtime,
    /// returning a drop-cancellable [`TokioTask`].
    ///
    /// Available only when a user crate explicitly enables the `baml_native_rt/tokio`
    /// feature. First-party `std_*` crates never enable this feature.
    #[cfg(feature = "tokio")]
    #[inline]
    pub fn tokio_spawn<F>(&self, fut: F) -> TokioTask<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        TokioBridge::tokio_spawn(fut)
    }

    /// Spawns a blocking closure onto the opt-in [`TokioBridge`] blocking pool,
    /// returning a drop-cancellable [`TokioTask`].
    #[cfg(feature = "tokio")]
    #[inline]
    pub fn tokio_spawn_blocking<F, T>(&self, f: F) -> TokioTask<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        TokioBridge::tokio_spawn_blocking(f)
    }
}

impl<'s, 'gc> AsyncGc<'s, 'gc> {
    #[inline]
    fn get_async_raw<M: ?Sized>(&self, root: &AsyncRoot<'s, M>) -> __glue::RawVal {
        let mut out = __glue::RawVal::NULL;
        unsafe { ffi::baml_native_rt_async_root_get(self.op_ptr, root.slot, &raw mut out) };
        out
    }

    #[inline]
    pub fn borrow<'a, M: ?Sized>(&'a self, root: &AsyncRoot<'s, M>) -> Ref<'a, M> {
        Ref::from_raw(self.get_async_raw(root))
    }

    #[inline]
    pub fn str<'a>(&'a self, root: &AsyncRoot<'s, Str>) -> &'a str {
        unsafe { __glue::borrow_str(self.get_async_raw(root)) }
    }

    #[inline]
    pub fn bytes(&self, root: &AsyncRoot<'s, Bytes>) -> BamlBytes {
        unsafe { __glue::borrow_bytes(self.get_async_raw(root)) }
    }

    #[inline]
    pub fn bigint_le_bytes(&self, root: &AsyncRoot<'s, Bigint>) -> Vec<u8> {
        unsafe { __glue::read_bigint_le_bytes(self.get_async_raw(root)) }
    }

    #[inline]
    pub fn rust_ref<'a, T: RustClassBacking>(&'a self, root: &AsyncRoot<'s, T::Marker>) -> &'a T {
        unsafe { __glue::borrow_rust_class::<T>(self.get_async_raw(root)) }
    }

    #[inline]
    pub fn rust_arc<T: RustClassBacking>(&self, root: &AsyncRoot<'s, T::Marker>) -> Arc<T> {
        unsafe { __glue::share_rust_class::<T>(self.get_async_raw(root)) }
    }

    #[inline]
    pub fn to_owned<T: FromBaml>(&self, root: &AsyncRoot<'s, T::Marker>) -> T {
        T::from_baml(&self.gc, self.borrow(root))
    }

    /// Copies an [`AsyncRoot`] into a local `'gc` [`Root`] (for passing into
    /// sync `Class::alloc` builders inside `with_gc`).
    #[inline]
    pub fn local<M: ?Sized>(&mut self, root: &AsyncRoot<'s, M>) -> Root<'gc, M> {
        let raw = self.get_async_raw(root);
        self.gc.push_raw(raw)
    }

    /// Promotes a local `'gc` [`Root`] into a task-owned [`AsyncRoot`] that
    /// survives across `.await` points and STW GC.
    #[inline]
    #[allow(clippy::needless_pass_by_value)]
    pub fn promote<M: ?Sized>(&mut self, local: Root<'gc, M>) -> AsyncRoot<'s, M> {
        let raw = self.gc.get_root_raw(&local);
        let slot = unsafe { ffi::baml_native_rt_async_root_push(self.op_ptr, &raw const raw) };
        AsyncRoot::from_slot(slot)
    }

    /// Allocates an owned Rust value onto the BAML heap and promotes it to an [`AsyncRoot`].
    #[inline]
    pub fn alloc_async<T: ToBaml>(&mut self, val: T) -> AsyncRoot<'s, T::Marker> {
        let local = self.gc.alloc_owned(val);
        self.promote(local)
    }

    /// Releases `root`, so its slot can be reused. A long-running async
    /// function that roots a value per item of work releases each when done,
    /// or its table of roots grows until it returns.
    #[inline]
    #[allow(clippy::needless_pass_by_value)]
    pub fn release<M: ?Sized>(&mut self, root: AsyncRoot<'s, M>) {
        // SAFETY: `root` is a slot of this operation, consumed here so it is
        // not read again. The worker is RUNNING, so no collection traces the
        // table meanwhile.
        unsafe { ffi::baml_native_rt_async_root_free(self.op_ptr, root.slot) };
    }
}

/// High-level kind of a BAML runtime [`Type<'s>`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeKind {
    Null = 0,
    Bool = 1,
    Int = 2,
    Float = 3,
    String = 4,
    Bytes = 5,
    Bigint = 6,
    Class = 7,
    Enum = 8,
    EnumVariant = 9,
    Interface = 10,
    Array = 11,
    Map = 12,
    Tuple = 13,
    Union = 14,
    Function = 15,
    Future = 16,
    Literal = 17,
    Type = 18,
    Never = 19,
    Unknown = 20,
    Other = 21,
}

impl TypeKind {
    #[inline]
    const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Null,
            1 => Self::Bool,
            2 => Self::Int,
            3 => Self::Float,
            4 => Self::String,
            5 => Self::Bytes,
            6 => Self::Bigint,
            7 => Self::Class,
            8 => Self::Enum,
            9 => Self::EnumVariant,
            10 => Self::Interface,
            11 => Self::Array,
            12 => Self::Map,
            13 => Self::Tuple,
            14 => Self::Union,
            15 => Self::Function,
            16 => Self::Future,
            17 => Self::Literal,
            18 => Self::Type,
            19 => Self::Never,
            20 => Self::Unknown,
            _ => Self::Other,
        }
    }
}

/// GC-rooted runtime type handle (passed for generic type parameters under sync `//rust:allow_object_writes`).
///
/// Backed by a slot on the call's GC root stack (just like [`Root<'s, M>`]) so it
/// survives moving GC. `!Send + !Sync` to stay bound to the active sync GC scope `'s`.
#[derive(Clone, Copy, Debug)]
pub struct Type<'s> {
    slot: usize,
    _marker: PhantomData<(&'s (), *mut ())>,
}

impl<'s> Type<'s> {
    #[inline]
    pub(crate) const fn from_slot(slot: usize) -> Self {
        Self {
            slot,
            _marker: PhantomData,
        }
    }

    /// Returns the coarse [`TypeKind`] of this runtime type.
    #[inline]
    pub fn kind(self, gc: &Gc<'s>) -> TypeKind {
        let code = unsafe { ffi::baml_native_rt_type_kind(gc.ctx, self.slot) };
        TypeKind::from_u8(code)
    }

    /// Formats this runtime type as a human-readable BAML type string.
    #[inline]
    pub fn display(self, gc: &Gc<'s>) -> String {
        unsafe { __glue::type_display(gc.ctx, self.slot) }
    }

    /// Returns `true` if `val` satisfies this runtime type (`val is T`).
    #[inline]
    pub fn admits<M: ?Sized>(self, gc: &Gc<'s>, val: &Root<'s, M>) -> bool {
        unsafe { ffi::baml_native_rt_value_is_type(gc.ctx, val.slot, self.slot) != 0 }
    }

    /// If this type is an array (`T[]`), returns a GC-rooted handle to its element type `T`.
    #[inline]
    pub fn array_elem(self, gc: &mut Gc<'s>) -> Option<Type<'s>> {
        let mut slot = 0usize;
        let ok =
            unsafe { ffi::baml_native_rt_type_array_elem(gc.ctx, self.slot, &raw mut slot) != 0 };
        ok.then(|| Type::from_slot(slot))
    }

    /// If this type is a map (`map<K, V>`), returns GC-rooted handles to `(K, V)`.
    #[inline]
    pub fn map_kv(self, gc: &mut Gc<'s>) -> Option<(Type<'s>, Type<'s>)> {
        let mut k_slot = 0usize;
        let mut v_slot = 0usize;
        let ok = unsafe {
            ffi::baml_native_rt_type_map_kv(gc.ctx, self.slot, &raw mut k_slot, &raw mut v_slot)
                != 0
        };
        ok.then(|| (Type::from_slot(k_slot), Type::from_slot(v_slot)))
    }
}

/// Task-rooted runtime type handle for `//rust:allow_object_writes + //rust:async` (`Send + Sync`).
#[derive(Clone, Copy, Debug)]
pub struct AsyncType<'s> {
    slot: u32,
    _marker: PhantomData<&'s ()>,
}

/// Dynamic thrown value for sync `//rust:allow_object_writes` (`throws E` / `throws unknown`).
#[derive(Debug)]
pub struct Thrown<'s>(pub Root<'s, Any>);

/// Dynamic thrown value for async `//rust:allow_object_writes + //rust:async` (`Send + Sync`).
#[derive(Debug)]
pub struct AsyncThrown<'s>(pub AsyncRoot<'s, Any>);

fn runtime_argv_for_ctx(ctx: *mut BamlCtx) -> Vec<String> {
    unsafe extern "C" fn push_arg(out: *mut c_void, ptr: *const u8, len: usize) {
        let vec = unsafe { &mut *out.cast::<Vec<String>>() };
        let bytes = if ptr.is_null() || len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(ptr, len) }
        };
        vec.push(String::from_utf8_lossy(bytes).into_owned());
    }
    let mut out: Vec<String> = Vec::new();
    unsafe {
        ffi::baml_native_rt_argv_visit(ctx, (&raw mut out).cast::<c_void>(), push_arg);
    }
    out
}

// ── Static Send/Sync Compile-Time Assertions ─────────────────────────────────

const _: fn() = || {
    fn assert_send<T: Send>() {}
    fn assert_sync<T: Sync>() {}
    fn assert_send_sync_static<T: Send + Sync + 'static>() {}

    assert_send_sync_static::<BamlBytes>();
    assert_send_sync_static::<SmallStr>();
    assert_send::<AsyncCx<'_>>();
    assert_send::<AsyncRoot<'_, Str>>();
    assert_sync::<AsyncRoot<'_, Str>>();
    assert_send::<AsyncType<'_>>();
    assert_sync::<AsyncType<'_>>();
    assert_send::<AsyncThrown<'_>>();
    assert_sync::<AsyncThrown<'_>>();
};

// ── External C-ABI Symbols Exported by `bex2_runtime` ────────────────────────

#[allow(improper_ctypes)]
mod ffi {
    use std::ffi::c_void;

    use bex2_heap_types::StartedCall;

    use super::{__glue::RawVal, BamlCtx};

    pub(crate) type NativeAsyncPollFn = unsafe extern "C" fn(
        fut_ptr: *mut c_void,
        waker_data: *const c_void,
        ctx: *mut BamlCtx,
        out_val: *mut RawVal,
    ) -> u64;

    pub(crate) type NativeAsyncDropFn = unsafe extern "C" fn(fut_ptr: *mut c_void);

    unsafe extern "C" {
        /// Link-time BEP-092 ABI fingerprint symbol (`NB-76`).
        pub(crate) static baml_abi_v8_3e9b4a1c: u8;

        pub(crate) fn baml_native_rt_alloc_string(
            ctx: *mut BamlCtx,
            ptr: *const u8,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_alloc_bytes(
            ctx: *mut BamlCtx,
            ptr: *const u8,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_bytes_alloc_zeroed(
            ctx: *mut BamlCtx,
            len: usize,
            out: *mut RawVal,
        ) -> u8;
        pub(crate) fn baml_native_rt_bytes_get(
            ctx: *mut BamlCtx,
            bytes_slot: usize,
            idx: usize,
            out: *mut u8,
        ) -> u8;
        pub(crate) fn baml_native_rt_bytes_set(
            ctx: *mut BamlCtx,
            bytes_slot: usize,
            idx: usize,
            byte: u8,
        ) -> u8;
        pub(crate) fn baml_native_rt_bytes_write_at(
            ctx: *mut BamlCtx,
            bytes_slot: usize,
            offset: usize,
            src_ptr: *const u8,
            src_len: usize,
        ) -> u8;
        pub(crate) fn baml_native_rt_alloc_bigint(
            ctx: *mut BamlCtx,
            le_bytes_ptr: *const u8,
            le_bytes_len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_argv_visit(
            ctx: *mut BamlCtx,
            user_data: *mut c_void,
            push_fn: unsafe extern "C" fn(*mut c_void, *const u8, usize),
        );
        pub(crate) fn baml_native_rt_type_prim(ctx: *mut BamlCtx, kind: u8, out: *mut RawVal);
        pub(crate) fn baml_native_rt_type_named(
            ctx: *mut BamlCtx,
            is_enum: bool,
            desc_ptr: *const u8,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_type_compound(
            ctx: *mut BamlCtx,
            kind: u8,
            args: *const RawVal,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_alloc_typed_array(
            ctx: *mut BamlCtx,
            elem_ty: *const RawVal,
            elems: *const RawVal,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_array_new_typed(
            ctx: *mut BamlCtx,
            elem_ty: *const RawVal,
            cap: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_array_push(
            ctx: *mut BamlCtx,
            arr_slot: usize,
            elem: *const RawVal,
        );
        pub(crate) fn baml_native_rt_array_set(
            ctx: *mut BamlCtx,
            arr_slot: usize,
            idx: usize,
            elem: *const RawVal,
        ) -> u8;
        pub(crate) fn baml_native_rt_array_pop(
            ctx: *mut BamlCtx,
            arr_slot: usize,
            out: *mut RawVal,
        ) -> u8;
        pub(crate) fn baml_native_rt_array_insert(
            ctx: *mut BamlCtx,
            arr_slot: usize,
            idx: usize,
            elem: *const RawVal,
        ) -> u8;
        pub(crate) fn baml_native_rt_array_remove(
            ctx: *mut BamlCtx,
            arr_slot: usize,
            idx: usize,
            out: *mut RawVal,
        ) -> u8;
        pub(crate) fn baml_native_rt_array_clear(ctx: *mut BamlCtx, arr_slot: usize);
        pub(crate) fn baml_native_rt_alloc_typed_map(
            ctx: *mut BamlCtx,
            key_ty: *const RawVal,
            val_ty: *const RawVal,
            keys: *const RawVal,
            vals: *const RawVal,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_map_new_typed(
            ctx: *mut BamlCtx,
            key_ty: *const RawVal,
            val_ty: *const RawVal,
            cap: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_map_set(
            ctx: *mut BamlCtx,
            map_slot: usize,
            key: *const RawVal,
            val: *const RawVal,
        );
        pub(crate) fn baml_native_rt_map_get_str(
            map: *const RawVal,
            key: *const u8,
            key_len: usize,
            out: *mut RawVal,
        ) -> u8;
        pub(crate) fn baml_native_rt_map_get(
            ctx: *mut BamlCtx,
            map_slot: usize,
            key: *const RawVal,
            out: *mut RawVal,
        ) -> u8;
        pub(crate) fn baml_native_rt_map_remove(
            ctx: *mut BamlCtx,
            map_slot: usize,
            key: *const RawVal,
            out: *mut RawVal,
        ) -> u8;
        pub(crate) fn baml_native_rt_map_clear(ctx: *mut BamlCtx, map_slot: usize);
        pub(crate) fn baml_native_rt_type_kind(ctx: *mut BamlCtx, ty_slot: usize) -> u8;
        pub(crate) fn baml_native_rt_type_display(
            ctx: *mut BamlCtx,
            ty_slot: usize,
            user_data: *mut c_void,
            write_fn: unsafe extern "C" fn(*mut c_void, *const u8, usize),
        );
        pub(crate) fn baml_native_rt_alloc_rust_object(
            ctx: *mut BamlCtx,
            class: *const u8,
            ty_slot: usize,
            data: *mut c_void,
            vtable: *const bex2_heap_types::RustPayloadVTable,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_type_of(ctx: *mut BamlCtx, val_slot: usize, out: *mut RawVal);
        pub(crate) fn baml_native_rt_type_part(
            ctx: *mut BamlCtx,
            ty_slot: usize,
            part: u8,
            index: usize,
            out: *mut RawVal,
        ) -> u8;
        pub(crate) fn baml_native_rt_value_is_type(
            ctx: *mut BamlCtx,
            val_slot: usize,
            ty_slot: usize,
        ) -> u8;
        pub(crate) fn baml_native_rt_type_array_elem(
            ctx: *mut BamlCtx,
            ty_slot: usize,
            out_slot: *mut usize,
        ) -> u8;
        pub(crate) fn baml_native_rt_type_map_kv(
            ctx: *mut BamlCtx,
            ty_slot: usize,
            out_k_slot: *mut usize,
            out_v_slot: *mut usize,
        ) -> u8;
        pub(crate) fn baml_native_rt_call_start(
            ctx: *mut BamlCtx,
            op_ptr: *mut c_void,
            func_slot: u32,
            args: *const RawVal,
            arg_count: usize,
            out: *mut StartedCall,
            wake_fn: unsafe extern "C" fn(*mut c_void),
            drop_fn: unsafe extern "C" fn(*mut c_void),
            wake_ctx: *mut c_void,
        ) -> u8;
        pub(crate) fn baml_native_rt_call_try_poll(
            ctx: *mut BamlCtx,
            op_ptr: *mut c_void,
            slot: u32,
        ) -> u8;
        pub(crate) fn baml_native_rt_call_cancel(op_ptr: *mut c_void, call: *const StartedCall);
        pub(crate) fn baml_native_rt_swap_poll_ctx(new_ctx: *mut c_void) -> *mut c_void;
        pub(crate) fn baml_native_rt_get_poll_ctx() -> *mut c_void;
        pub(crate) fn baml_native_rt_sysop_policy(kind: u8) -> u8;
        pub(crate) fn baml_native_rt_set_deferred_panic(kind: u8, ptr: *const u8, len: usize);
        pub(crate) fn baml_native_rt_take_deferred_panic(
            user_data: *mut c_void,
            sink: unsafe extern "C" fn(*mut c_void, u8, *const u8, usize),
        ) -> u8;
        pub(crate) fn baml_native_rt_take_and_throw_deferred_panic(ctx: *mut BamlCtx) -> u8;
        pub(crate) fn baml_native_rt_alloc_typed_tuple(
            ctx: *mut BamlCtx,
            elem_tys: *const RawVal,
            elems: *const RawVal,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_alloc_instance_by_class(
            ctx: *mut BamlCtx,
            class_ptr: *const u8,
            fields: *const RawVal,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_alloc_rust_class_by_class(
            ctx: *mut BamlCtx,
            class_ptr: *const u8,
            owned_data: *mut c_void,
            vtable: *const bex2_heap_types::RustPayloadVTable,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_root_mark(ctx: *mut BamlCtx) -> usize;
        pub(crate) fn baml_native_rt_push_root(ctx: *mut BamlCtx, val: *const RawVal) -> usize;
        pub(crate) fn baml_native_rt_get_root(ctx: *mut BamlCtx, slot: usize, out: *mut RawVal);
        pub(crate) fn baml_native_rt_set_root(ctx: *mut BamlCtx, slot: usize, val: *const RawVal);
        pub(crate) fn baml_native_rt_pop_roots_to(ctx: *mut BamlCtx, mark: usize);
        pub(crate) fn baml_native_rt_set_exception(
            ctx: *mut BamlCtx,
            val: *const RawVal,
            is_panic: bool,
        );
        pub(crate) fn baml_native_rt_throw_panic(
            ctx: *mut BamlCtx,
            ptr: *const u8,
            len: usize,
            is_todo: bool,
        );
        pub(crate) fn baml_native_rt_type_literal(ctx: *mut BamlCtx, slot: usize, out: *mut RawVal);
        pub(crate) fn baml_native_rt_alloc_panic(
            ctx: *mut BamlCtx,
            class: usize,
            fields: *const RawVal,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_enter_native(ctx: *mut BamlCtx);
        pub(crate) fn baml_native_rt_on_thread_stack(
            ctx: *mut BamlCtx,
            run: unsafe extern "C" fn(*mut c_void),
            data: *mut c_void,
        );
        pub(crate) fn baml_native_rt_exit_native(ctx: *mut BamlCtx);
        pub(crate) fn baml_native_rt_allow_gc(ctx: *mut BamlCtx);
        pub(crate) fn baml_native_rt_should_yield(ctx: *mut BamlCtx) -> u8;
        pub(crate) fn baml_native_rt_async_start(
            ctx: *mut BamlCtx,
            fut_ptr: *mut c_void,
            poll_fn: NativeAsyncPollFn,
            drop_fn: NativeAsyncDropFn,
        ) -> *mut c_void;
        pub(crate) fn baml_native_rt_async_set_fut(op_ptr: *mut c_void, fut_ptr: *mut c_void);
        pub(crate) fn baml_native_rt_async_drop(op_ptr: *mut c_void);
        pub(crate) fn baml_native_rt_async_root_push(
            op_ptr: *mut c_void,
            val: *const RawVal,
        ) -> u32;
        pub(crate) fn baml_native_rt_async_root_get(
            op_ptr: *mut c_void,
            slot: u32,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_async_scope_begin(op_ptr: *mut c_void) -> u32;
        pub(crate) fn baml_native_rt_async_scope_end(op_ptr: *mut c_void, outer: u32);
        pub(crate) fn baml_native_rt_drop_exception(ctx: *mut BamlCtx) -> u8;
        pub(crate) fn baml_native_rt_async_root_free(op_ptr: *mut c_void, slot: u32);
        pub(crate) fn baml_native_rt_async_id(op_ptr: *mut c_void) -> u64;
        pub(crate) fn baml_native_rt_waker_clone(data: *const c_void) -> *const c_void;
        pub(crate) fn baml_native_rt_waker_wake(data: *const c_void);
        pub(crate) fn baml_native_rt_waker_wake_by_ref(data: *const c_void);
        pub(crate) fn baml_native_rt_waker_drop(data: *const c_void);
        pub(crate) fn baml_native_rt_set_async_fast_result(
            ctx: *mut BamlCtx,
            val: *const RawVal,
        ) -> *mut c_void;
        pub(crate) fn baml_native_rt_task_is_cancelled(ctx: *mut BamlCtx) -> u8;
    }
}

// ── Hidden Glue Helpers Called by Generated Code & Workspace Reflection ──────

#[doc(hidden)]
#[allow(clippy::cast_ptr_alignment)]
pub mod __glue {
    use std::{
        mem::size_of,
        ptr::{self, NonNull},
        sync::atomic::{AtomicU32, Ordering, fence},
    };

    use bex2_heap_types::{
        ArrayObject, ArrayStorageObject, BigIntObject, BytesObject, ClassObject, EnumObject,
        EnumVariantObject, InstanceObject, LangPackage, MapEntries, MapObject, Object,
        ObjectHeader, PackageKind, RustInstanceObject, RustPayloadVTable, SharedValue,
        SmallStringObject, StringObject, StringSliceObject, TAG_TRUNC_ENUM, ThinPtr,
        TombstoneObject, TruncatedTypeTag, TupleObject, TupleSlot, TypeObject, arc_payload_vtable,
        arc_payload_vtable_cloneable, arc_payload_vtable_eq, atomic_load_u128_relaxed,
    };

    use super::{
        Any, Arc, Array, AsyncCx, AsyncRoot, AsyncThrown, AsyncType, BamlBytes, BamlCtx, BamlStr,
        BigInt, Bigint, Bytes, Context, Future, Infallible, Json, ManuallyDrop, PhantomData, Pin,
        Poll, PollCtxGuard, RawWaker, RawWakerVTable, Ref, Root, RustClassBacking, Str, Thrown,
        Type, TypeId, Waker, c_void, ffi,
    };

    /// 16-byte C-ABI value slot (`bex2_heap_types::Value`), hidden from safe public API.
    pub type RawVal = bex2_heap_types::Value;

    /// Byte offset of `MutatorHeader::card_table_bias` inside `OSWorker` (`*mut BamlCtx`).
    /// SYNC: must match `bex2_abi::OS_WORKER_CARD_TABLE_BIAS_OFFSET` (verified in `bex2_runtime/tests/runtime_tests.rs`).
    pub const CARD_TABLE_BIAS_OFFSET: usize = 32;

    pub use bex2_heap_types::{CARD_DIRTY, CARD_SHIFT, dirty_card_atomic};

    macro_rules! tail_offset_of {
        ($ty:ty, $field:ident) => {{
            #[repr(C, align(16))]
            struct Scratch([u8; 256]);
            let scratch = Scratch([0; 256]);
            let base = &raw const scratch;
            #[allow(clippy::ptr_as_ptr)]
            let wide = ptr::slice_from_raw_parts(base.cast::<TombstoneObject>(), 0) as *const $ty;
            unsafe {
                (&raw const (*wide).$field)
                    .cast::<u8>()
                    .offset_from_unsigned(base.cast::<u8>())
            }
        }};
    }

    pub use bex2_heap_types::ObjectLayout;

    pub(crate) const ARRAY_STORAGE_DATA_OFFSET: usize = ArrayStorageObject::DATA_OFFSET;
    pub(crate) const TUPLE_DATA_OFFSET: usize = tail_offset_of!(TupleObject, data);
    pub(crate) const INSTANCE_SLOTS_OFFSET: usize = tail_offset_of!(InstanceObject, slots);
    pub(crate) const BIGINT_LIMBS_OFFSET: usize = tail_offset_of!(BigIntObject, limbs);
    #[cfg(test)]
    pub(crate) const RUST_INSTANCE_SLOTS_OFFSET: usize = tail_offset_of!(RustInstanceObject, slots);

    const ASYNC_DONE: u64 = 0;
    const ASYNC_WAIT: u64 = 1;
    const ASYNC_THREW: u64 = 2;

    /// Forces a link-time reference to `baml_abi_v8_3e9b4a1c` (`NB-76`).
    #[inline]
    pub fn verify_abi_link() {
        let _ = std::hint::black_box(&raw const ffi::baml_abi_v8_3e9b4a1c);
    }

    // ── Internal Unsafe Marshaling Traits ────────────────────────────────────

    pub trait __BamlCtxMarker {
        fn as_baml_ctx_ptr(ptr: *mut Self) -> *mut BamlCtx;
    }

    impl __BamlCtxMarker for BamlCtx {
        #[inline]
        fn as_baml_ctx_ptr(ptr: *mut Self) -> *mut BamlCtx {
            ptr
        }
    }

    /// Associates an owned Rust type with its safe `ToBaml` marker type.
    pub trait __BamlOwned {
        type Marker: ?Sized;
    }

    /// Associates an owned Rust type with its safe `FromBaml` marker type.
    pub trait __BamlFromOwned {
        type Marker: ?Sized;
    }

    /// What a standard library function can throw. It is separate from
    /// `__IntoThrownRawVal`, which panics also have: `?` on an error and on a
    /// panic give different variants of `OwnedThrow` and the like.
    pub trait __BamlError {}
    impl<T: __BamlFromOwned> __BamlError for T {}
    impl<M: ?Sized> __BamlError for Root<'_, M> {}
    impl<M: ?Sized> __BamlError for AsyncRoot<'_, M> {}

    pub unsafe trait __FromRawVal: Sized {
        unsafe fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self;
    }

    pub const PRIM_NULL: u8 = 1;
    pub const PRIM_BOOL: u8 = 2;
    pub const PRIM_INT: u8 = 3;
    pub const PRIM_FLOAT: u8 = 4;
    pub const PRIM_STRING: u8 = 5;
    pub const PRIM_BYTES: u8 = 6;
    pub const PRIM_BIGINT: u8 = 7;
    pub const PRIM_TYPE: u8 = 8;
    pub const PRIM_NEVER: u8 = 9;
    pub const PRIM_JSON: u8 = 10;
    pub const PRIM_TOML_ITEM: u8 = 11;

    #[inline]
    pub unsafe fn type_prim(ctx: *mut BamlCtx, kind: u8) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_type_prim(ctx, kind, &raw mut out) };
        out
    }

    #[inline]
    pub unsafe fn type_named(ctx: *mut BamlCtx, is_enum: bool, desc_ptr: *const u8) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_type_named(ctx, is_enum, desc_ptr, &raw mut out) };
        out
    }

    #[inline]
    pub unsafe fn type_compound(ctx: *mut BamlCtx, kind: u8, args: &[RawVal]) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_type_compound(ctx, kind, args.as_ptr(), args.len(), &raw mut out);
        }
        out
    }

    #[inline]
    pub unsafe fn type_class(ctx: *mut BamlCtx, class_ptr: *const u8) -> RawVal {
        unsafe { type_named(ctx, false, class_ptr) }
    }

    #[inline]
    pub unsafe fn type_enum(ctx: *mut BamlCtx, enum_ptr: *const u8) -> RawVal {
        unsafe { type_named(ctx, true, enum_ptr) }
    }

    #[inline]
    pub unsafe fn type_list(ctx: *mut BamlCtx, elem_ty: RawVal) -> RawVal {
        unsafe { type_compound(ctx, 0, &[elem_ty]) }
    }

    #[inline]
    pub unsafe fn type_optional(ctx: *mut BamlCtx, inner_ty: RawVal) -> RawVal {
        unsafe { type_compound(ctx, 1, &[inner_ty]) }
    }

    #[inline]
    pub unsafe fn type_map(ctx: *mut BamlCtx, key_ty: RawVal, val_ty: RawVal) -> RawVal {
        unsafe { type_compound(ctx, 2, &[key_ty, val_ty]) }
    }

    #[inline]
    pub unsafe fn type_tuple(ctx: *mut BamlCtx, elem_tys: &[RawVal]) -> RawVal {
        unsafe { type_compound(ctx, 3, elem_tys) }
    }

    /// The type in root `slot`, as it is written in BAML.
    pub unsafe fn type_display(ctx: *mut BamlCtx, slot: usize) -> String {
        unsafe extern "C" fn write_str(out: *mut c_void, ptr: *const u8, len: usize) {
            let s = unsafe { &mut *out.cast::<String>() };
            if !ptr.is_null() && len > 0 {
                let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
                s.push_str(&String::from_utf8_lossy(bytes));
            }
        }
        let mut out = String::new();
        unsafe {
            ffi::baml_native_rt_type_display(ctx, slot, (&raw mut out).cast::<c_void>(), write_str);
        }
        out
    }

    pub unsafe trait __ToRawVal<C: __BamlCtxMarker = BamlCtx> {
        unsafe fn to_raw(self, ctx: *mut C) -> RawVal;

        #[inline]
        unsafe fn baml_type(_ctx: *mut BamlCtx) -> RawVal {
            RawVal::NULL
        }
    }

    /// Maps a BEP-092 marker type (`Str`, `i64`, `Array<M>`, `Class::Instance`, `Any`, …)
    /// to its runtime `TypeObject` `RawVal` (or `RawVal::NULL` for untyped `Any`/`unknown`).
    ///
    /// Used by [`crate::Gc::array_builder`] and [`crate::Gc::map_builder`] so streaming container
    /// builders preserve the exact runtime element/key/value type tags.
    pub unsafe trait __BamlMarkerType {
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal;
    }

    unsafe impl __BamlMarkerType for Any {
        #[inline]
        unsafe fn marker_baml_type(_ctx: *mut BamlCtx) -> RawVal {
            RawVal::NULL
        }
    }

    unsafe impl __BamlMarkerType for Str {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_STRING) }
        }
    }

    unsafe impl __BamlMarkerType for Bytes {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_BYTES) }
        }
    }

    unsafe impl __BamlMarkerType for Bigint {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_BIGINT) }
        }
    }

    unsafe impl __BamlMarkerType for i64 {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_INT) }
        }
    }

    unsafe impl __BamlMarkerType for f64 {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_FLOAT) }
        }
    }

    unsafe impl __BamlMarkerType for bool {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_BOOL) }
        }
    }

    unsafe impl __BamlMarkerType for () {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_NULL) }
        }
    }

    unsafe impl __BamlMarkerType for Type<'_> {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_TYPE) }
        }
    }

    unsafe impl<M: __BamlMarkerType + ?Sized> __BamlMarkerType for Array<M> {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            let inner = unsafe { M::marker_baml_type(ctx) };
            unsafe { type_list(ctx, inner) }
        }
    }

    unsafe impl<K: __BamlMarkerType + ?Sized, V: __BamlMarkerType + ?Sized> __BamlMarkerType
        for crate::Map<K, V>
    {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
            let sk = unsafe { push_root_raw(ctx, K::marker_baml_type(ctx)) };
            let sv = unsafe { push_root_raw(ctx, V::marker_baml_type(ctx)) };
            unsafe { type_map(ctx, get_root_raw(ctx, sk), get_root_raw(ctx, sv)) }
        }
    }

    unsafe impl<M: __BamlMarkerType> __BamlMarkerType for Option<M> {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            let inner = unsafe { M::marker_baml_type(ctx) };
            unsafe { type_optional(ctx, inner) }
        }
    }

    unsafe impl<A: __BamlMarkerType> __BamlMarkerType for (A,) {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            let a = unsafe { A::marker_baml_type(ctx) };
            unsafe { type_tuple(ctx, &[a]) }
        }
    }

    unsafe impl<A: __BamlMarkerType, B: __BamlMarkerType> __BamlMarkerType for (A, B) {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
            let s0 = unsafe { push_root_raw(ctx, A::marker_baml_type(ctx)) };
            let s1 = unsafe { push_root_raw(ctx, B::marker_baml_type(ctx)) };
            unsafe { type_tuple(ctx, &[get_root_raw(ctx, s0), get_root_raw(ctx, s1)]) }
        }
    }

    unsafe impl<A: __BamlMarkerType, B: __BamlMarkerType, C: __BamlMarkerType> __BamlMarkerType
        for (A, B, C)
    {
        #[inline]
        unsafe fn marker_baml_type(ctx: *mut BamlCtx) -> RawVal {
            let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
            let s0 = unsafe { push_root_raw(ctx, A::marker_baml_type(ctx)) };
            let s1 = unsafe { push_root_raw(ctx, B::marker_baml_type(ctx)) };
            let s2 = unsafe { push_root_raw(ctx, C::marker_baml_type(ctx)) };
            unsafe {
                type_tuple(
                    ctx,
                    &[
                        get_root_raw(ctx, s0),
                        get_root_raw(ctx, s1),
                        get_root_raw(ctx, s2),
                    ],
                )
            }
        }
    }

    pub unsafe trait __IntoThrownRawVal<C: __BamlCtxMarker = BamlCtx> {
        unsafe fn into_thrown_raw(self, ctx: *mut C) -> (RawVal, bool);
    }

    pub unsafe trait __AsyncToRawVal {
        unsafe fn async_to_raw(self, ctx: *mut BamlCtx, op_ptr: *mut c_void) -> RawVal;
    }

    pub unsafe trait __AsyncIntoThrownRawVal {
        unsafe fn async_into_thrown_raw(
            self,
            ctx: *mut BamlCtx,
            op_ptr: *mut c_void,
        ) -> (RawVal, bool);
    }

    // ── Primitive / Std Impl Blocks for Internal Traits ──────────────────────

    macro_rules! impl_owned_marker {
        ($($ty:ty => $marker:ty),* $(,)?) => {
            $(
                impl __BamlOwned for $ty {
                    type Marker = $marker;
                }
                impl __BamlFromOwned for $ty {
                    type Marker = $marker;
                }
            )*
        };
    }

    macro_rules! impl_throw_delegate {
        ($($ty:ty),* $(,)?) => {
            $(
                unsafe impl __IntoThrownRawVal for $ty {
                    #[inline]
                    unsafe fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
                        (unsafe { self.to_raw(ctx) }, false)
                    }
                }
            )*
        };
    }

    macro_rules! impl_scalar_async_delegates {
        ($($ty:ty),* $(,)?) => {
            $(
                unsafe impl __AsyncToRawVal for $ty {
                    #[inline]
                    unsafe fn async_to_raw(self, ctx: *mut BamlCtx, _op_ptr: *mut c_void) -> RawVal {
                        unsafe { self.to_raw(ctx) }
                    }
                }
                unsafe impl __AsyncIntoThrownRawVal for $ty {
                    #[inline]
                    unsafe fn async_into_thrown_raw(
                        self,
                        ctx: *mut BamlCtx,
                        _op_ptr: *mut c_void,
                    ) -> (RawVal, bool) {
                        (unsafe { self.to_raw(ctx) }, false)
                    }
                }
            )*
        };
    }

    impl_owned_marker!(
        i64 => i64,
        f64 => f64,
        bool => bool,
        () => (),
        String => Str,
        Vec<u8> => Bytes,
        BamlStr => Str,
        BamlBytes => Bytes,
        Json => Any,
        BigInt => Bigint,
    );
    impl_throw_delegate!(
        i64,
        f64,
        bool,
        (),
        String,
        Vec<u8>,
        BamlStr,
        BamlBytes,
        Json,
        BigInt,
    );
    impl_scalar_async_delegates!(i64, f64, bool, ());

    unsafe impl __IntoThrownRawVal for Infallible {
        unsafe fn into_thrown_raw(self, _ctx: *mut BamlCtx) -> (RawVal, bool) {
            match self {}
        }
    }
    unsafe impl __AsyncToRawVal for Infallible {
        unsafe fn async_to_raw(self, _ctx: *mut BamlCtx, _op_ptr: *mut c_void) -> RawVal {
            match self {}
        }
    }
    unsafe impl __AsyncIntoThrownRawVal for Infallible {
        unsafe fn async_into_thrown_raw(
            self,
            _ctx: *mut BamlCtx,
            _op_ptr: *mut c_void,
        ) -> (RawVal, bool) {
            match self {}
        }
    }

    unsafe impl __FromRawVal for i64 {
        #[inline]
        unsafe fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
            raw.as_int()
                .expect("BEP-092 type mismatch: expected BAML int")
        }
    }
    unsafe impl __ToRawVal for i64 {
        #[inline]
        unsafe fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
            RawVal::int(self)
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_INT) }
        }
    }

    unsafe impl __FromRawVal for f64 {
        #[inline]
        unsafe fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
            raw.as_float()
                .expect("BEP-092 type mismatch: expected BAML float")
        }
    }
    unsafe impl __ToRawVal for f64 {
        #[inline]
        unsafe fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
            RawVal::float(self)
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_FLOAT) }
        }
    }

    unsafe impl __FromRawVal for bool {
        #[inline]
        unsafe fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
            raw.as_boolean()
                .expect("BEP-092 type mismatch: expected BAML bool")
        }
    }
    unsafe impl __ToRawVal for bool {
        #[inline]
        unsafe fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
            RawVal::boolean(self)
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_BOOL) }
        }
    }

    unsafe impl __FromRawVal for () {
        #[inline]
        unsafe fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
            assert!(raw.is_null(), "BEP-092 type mismatch: expected BAML null");
        }
    }
    unsafe impl __ToRawVal for () {
        #[inline]
        unsafe fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
            RawVal::NULL
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_NULL) }
        }
    }

    unsafe impl __FromRawVal for Infallible {
        #[inline]
        unsafe fn from_raw(_ctx: *mut BamlCtx, _raw: RawVal) -> Self {
            unreachable!("cannot decode a value of type `never`")
        }
    }
    unsafe impl __ToRawVal for Infallible {
        #[inline]
        unsafe fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
            match self {}
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_NEVER) }
        }
    }

    unsafe impl __FromRawVal for String {
        #[inline]
        unsafe fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
            unsafe { borrow_str(raw) }.to_owned()
        }
    }
    unsafe impl __ToRawVal for String {
        #[inline]
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            unsafe { self.as_str().to_raw(ctx) }
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_STRING) }
        }
    }
    impl __BamlOwned for &str {
        type Marker = Str;
    }
    unsafe impl __ToRawVal for &str {
        #[inline]
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            let mut out = RawVal::NULL;
            unsafe {
                ffi::baml_native_rt_alloc_string(ctx, self.as_ptr(), self.len(), &raw mut out);
            }
            out
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_STRING) }
        }
    }

    unsafe impl __FromRawVal for Vec<u8> {
        #[inline]
        unsafe fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
            unsafe { borrow_bytes(raw) }.to_vec()
        }
    }
    unsafe impl __ToRawVal for Vec<u8> {
        #[inline]
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            unsafe { self.as_slice().to_raw(ctx) }
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_BYTES) }
        }
    }
    impl __BamlOwned for &[u8] {
        type Marker = Bytes;
    }
    unsafe impl __ToRawVal for &[u8] {
        #[inline]
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            let mut out = RawVal::NULL;
            unsafe {
                ffi::baml_native_rt_alloc_bytes(ctx, self.as_ptr(), self.len(), &raw mut out);
            }
            out
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_BYTES) }
        }
    }

    unsafe impl __FromRawVal for BamlStr {
        #[inline]
        unsafe fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
            unsafe { snapshot_str_lease(raw) }
        }
    }
    unsafe impl __ToRawVal for BamlStr {
        #[inline]
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            unsafe { self.as_str().to_raw(ctx) }
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_STRING) }
        }
    }

    unsafe impl __FromRawVal for BamlBytes {
        #[inline]
        unsafe fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
            unsafe { borrow_bytes(raw) }
        }
    }
    unsafe impl __ToRawVal for BamlBytes {
        #[inline]
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            unsafe { self.as_slice().to_raw(ctx) }
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_BYTES) }
        }
    }

    unsafe impl __FromRawVal for Json {
        unsafe fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self {
            if raw.is_null() {
                return Self::Null;
            }
            if let Some(b) = raw.as_boolean() {
                return Self::Bool(b);
            }
            if let Some(i) = raw.as_int() {
                return Self::Int(i);
            }
            if let Some(f) = raw.as_float() {
                return Self::Float(f);
            }
            match value_layout(raw) {
                Some(
                    ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice,
                ) => Self::String(unsafe { borrow_str(raw) }.to_owned()),
                Some(ObjectLayout::BigInt) => {
                    Self::BigInt(BigInt(unsafe { read_bigint_le_bytes(raw) }))
                }
                Some(ObjectLayout::Array) => {
                    Self::Array(unsafe { take_list_with(ctx, raw, |c, r| Self::from_raw(c, r)) })
                }
                Some(ObjectLayout::Map) => {
                    let entries = unsafe {
                        take_map_with(
                            ctx,
                            raw,
                            |c, k| String::from_raw(c, k),
                            |c, v| Self::from_raw(c, v),
                        )
                    };
                    Self::Object(entries.into_iter().collect())
                }
                other => panic!("BEP-092 type mismatch: expected BAML json value, got {other:?}"),
            }
        }
    }
    unsafe impl __ToRawVal for Json {
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            match self {
                Self::Null => RawVal::NULL,
                Self::Bool(b) => RawVal::boolean(b),
                Self::Int(i) => RawVal::int(i),
                Self::Float(f) => RawVal::float(f),
                Self::BigInt(bi) => unsafe { bi.to_raw(ctx) },
                Self::String(s) => unsafe { s.to_raw(ctx) },
                Self::Array(items) => unsafe { alloc_list_with(ctx, items, |c, v| v.to_raw(c)) },
                Self::Object(map) => unsafe {
                    alloc_map_with(
                        ctx,
                        map.into_iter().collect(),
                        |c, k| k.to_raw(c),
                        |c, v| v.to_raw(c),
                    )
                },
            }
        }
    }

    unsafe impl __FromRawVal for BigInt {
        #[inline]
        unsafe fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
            Self(unsafe { read_bigint_le_bytes(raw) })
        }
    }
    unsafe impl __ToRawVal for BigInt {
        #[inline]
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            let mut out = RawVal::NULL;
            unsafe {
                ffi::baml_native_rt_alloc_bigint(ctx, self.0.as_ptr(), self.0.len(), &raw mut out);
            }
            out
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_BIGINT) }
        }
    }

    impl<T: __BamlOwned> __BamlOwned for Option<T>
    where
        T::Marker: Sized,
    {
        type Marker = Option<T::Marker>;
    }
    impl<T: __BamlFromOwned> __BamlFromOwned for Option<T>
    where
        T::Marker: Sized,
    {
        type Marker = Option<T::Marker>;
    }
    unsafe impl<T: __FromRawVal> __FromRawVal for Option<T> {
        #[inline]
        unsafe fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self {
            if raw.is_null() {
                None
            } else {
                Some(unsafe { T::from_raw(ctx, raw) })
            }
        }
    }
    unsafe impl<T: __ToRawVal> __ToRawVal for Option<T> {
        #[inline]
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            match self {
                Some(v) => unsafe { v.to_raw(ctx) },
                None => RawVal::NULL,
            }
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            let inner = unsafe { T::baml_type(ctx) };
            unsafe { type_optional(ctx, inner) }
        }
    }
    unsafe impl<T: __AsyncToRawVal> __AsyncToRawVal for Option<T> {
        #[inline]
        unsafe fn async_to_raw(self, ctx: *mut BamlCtx, op_ptr: *mut c_void) -> RawVal {
            match self {
                Some(v) => unsafe { v.async_to_raw(ctx, op_ptr) },
                None => RawVal::NULL,
            }
        }
    }
    unsafe impl<T: __AsyncToRawVal> __AsyncIntoThrownRawVal for Option<T> {
        #[inline]
        unsafe fn async_into_thrown_raw(
            self,
            ctx: *mut BamlCtx,
            op_ptr: *mut c_void,
        ) -> (RawVal, bool) {
            (unsafe { self.async_to_raw(ctx, op_ptr) }, false)
        }
    }

    impl<T: __BamlOwned> __BamlOwned for Vec<T> {
        type Marker = Array<T::Marker>;
    }
    impl<T: __BamlFromOwned> __BamlFromOwned for Vec<T> {
        type Marker = Array<T::Marker>;
    }
    unsafe impl<T: __FromRawVal> __FromRawVal for Vec<T> {
        unsafe fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self {
            unsafe { take_list_with(ctx, raw, |c, r| T::from_raw(c, r)) }
        }
    }
    unsafe impl<T: __ToRawVal> __ToRawVal for Vec<T> {
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            let elem_ty = unsafe { T::baml_type(ctx) };
            unsafe { alloc_list_typed_with(ctx, elem_ty, self, |c, v| v.to_raw(c)) }
        }
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            let inner = unsafe { T::baml_type(ctx) };
            unsafe { type_list(ctx, inner) }
        }
    }

    unsafe impl<A: __FromRawVal> __FromRawVal for (A,) {
        unsafe fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self {
            let e0 = unsafe { tuple_get(raw, 0) };
            (unsafe { A::from_raw(ctx, e0) },)
        }
    }
    unsafe impl<A: __ToRawVal> __ToRawVal for (A,) {
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
            let st0 = unsafe { push_root_raw(ctx, A::baml_type(ctx)) };
            let s0 = unsafe { push_root_raw(ctx, self.0.to_raw(ctx)) };
            unsafe { alloc_tuple_typed(ctx, &[get_root_raw(ctx, st0)], &[get_root_raw(ctx, s0)]) }
        }
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_tuple(ctx, &[A::baml_type(ctx)]) }
        }
    }

    unsafe impl<A: __FromRawVal, B: __FromRawVal> __FromRawVal for (A, B) {
        unsafe fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self {
            let e0 = unsafe { tuple_get(raw, 0) };
            let e1 = unsafe { tuple_get(raw, 1) };
            (unsafe { A::from_raw(ctx, e0) }, unsafe {
                B::from_raw(ctx, e1)
            })
        }
    }
    unsafe impl<A: __ToRawVal, B: __ToRawVal> __ToRawVal for (A, B) {
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
            let st0 = unsafe { push_root_raw(ctx, A::baml_type(ctx)) };
            let st1 = unsafe { push_root_raw(ctx, B::baml_type(ctx)) };
            let s0 = unsafe { push_root_raw(ctx, self.0.to_raw(ctx)) };
            let s1 = unsafe { push_root_raw(ctx, self.1.to_raw(ctx)) };
            unsafe {
                alloc_tuple_typed(
                    ctx,
                    &[get_root_raw(ctx, st0), get_root_raw(ctx, st1)],
                    &[get_root_raw(ctx, s0), get_root_raw(ctx, s1)],
                )
            }
        }
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
            let st0 = unsafe { push_root_raw(ctx, A::baml_type(ctx)) };
            let st1 = unsafe { push_root_raw(ctx, B::baml_type(ctx)) };
            unsafe { type_tuple(ctx, &[get_root_raw(ctx, st0), get_root_raw(ctx, st1)]) }
        }
    }

    unsafe impl<M: ?Sized> __ToRawVal for Root<'_, M> {
        #[inline]
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            let mut out = RawVal::NULL;
            unsafe { ffi::baml_native_rt_get_root(ctx, self.slot, &raw mut out) };
            out
        }
    }

    /// `__IntoThrownRawVal` for generic types whose value never throws and
    /// converts through `__ToRawVal::to_raw`.
    macro_rules! via_to_raw {
        ($([$($g:tt)*] $ty:ty;)*) => {$(
            unsafe impl<$($g)*> __IntoThrownRawVal for $ty {
                #[inline]
                unsafe fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
                    (unsafe { self.to_raw(ctx) }, false)
                }
            }
        )*};
    }
    via_to_raw! {
        [T: __ToRawVal] Option<T>;
        [T: __ToRawVal] Vec<T>;
        [A: __ToRawVal] (A,);
        [A: __ToRawVal, B: __ToRawVal] (A, B);
        [M: ?Sized] Root<'_, M>;
    }

    unsafe impl __ToRawVal for Type<'_> {
        #[inline]
        unsafe fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
            let mut out = RawVal::NULL;
            unsafe { ffi::baml_native_rt_get_root(ctx, self.slot, &raw mut out) };
            out
        }
        #[inline]
        unsafe fn baml_type(ctx: *mut BamlCtx) -> RawVal {
            unsafe { type_prim(ctx, PRIM_TYPE) }
        }
    }

    unsafe impl __IntoThrownRawVal for Thrown<'_> {
        #[inline]
        unsafe fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
            (unsafe { self.0.to_raw(ctx) }, false)
        }
    }

    unsafe impl<M: ?Sized> __AsyncToRawVal for AsyncRoot<'_, M> {
        #[inline]
        unsafe fn async_to_raw(self, _ctx: *mut BamlCtx, op_ptr: *mut c_void) -> RawVal {
            let mut out = RawVal::NULL;
            unsafe { ffi::baml_native_rt_async_root_get(op_ptr, self.slot, &raw mut out) };
            out
        }
    }
    unsafe impl<M: ?Sized> __AsyncIntoThrownRawVal for AsyncRoot<'_, M> {
        #[inline]
        unsafe fn async_into_thrown_raw(
            self,
            ctx: *mut BamlCtx,
            op_ptr: *mut c_void,
        ) -> (RawVal, bool) {
            (unsafe { self.async_to_raw(ctx, op_ptr) }, false)
        }
    }

    unsafe impl __AsyncToRawVal for AsyncType<'_> {
        #[inline]
        unsafe fn async_to_raw(self, _ctx: *mut BamlCtx, op_ptr: *mut c_void) -> RawVal {
            let mut out = RawVal::NULL;
            unsafe { ffi::baml_native_rt_async_root_get(op_ptr, self.slot, &raw mut out) };
            out
        }
    }

    unsafe impl __AsyncIntoThrownRawVal for AsyncThrown<'_> {
        #[inline]
        unsafe fn async_into_thrown_raw(
            self,
            ctx: *mut BamlCtx,
            op_ptr: *mut c_void,
        ) -> (RawVal, bool) {
            (unsafe { self.0.async_to_raw(ctx, op_ptr) }, false)
        }
    }

    // ── Low-Level Object Layout & Access Helpers ─────────────────────────────

    #[inline]
    fn value_as_raw_ptr(raw: RawVal) -> *mut u8 {
        raw.as_ptr()
            .map_or(ptr::null_mut(), |p| p.addr().as_ptr().cast::<u8>())
    }

    #[inline]
    pub fn value_layout(raw: RawVal) -> Option<ObjectLayout> {
        raw.as_ptr()
            .map(|p| unsafe { (*p.addr().as_ptr().cast::<ObjectHeader>()).layout })
    }

    #[inline]
    pub(crate) unsafe fn array_storage_data_ptr(raw: *mut u8) -> *mut SharedValue {
        unsafe { raw.add(ARRAY_STORAGE_DATA_OFFSET).cast::<SharedValue>() }
    }

    #[inline]
    pub(crate) unsafe fn tuple_data_ptr(raw: *mut u8) -> *mut TupleSlot {
        unsafe { raw.add(TUPLE_DATA_OFFSET).cast::<TupleSlot>() }
    }

    #[inline]
    pub(crate) unsafe fn instance_slots_ptr(raw: *mut u8) -> *mut SharedValue {
        unsafe { raw.add(INSTANCE_SLOTS_OFFSET).cast::<SharedValue>() }
    }

    #[inline]
    pub(crate) unsafe fn bigint_limbs_ptr(raw: *mut u8) -> *mut u64 {
        unsafe { raw.add(BIGINT_LIMBS_OFFSET).cast::<u64>() }
    }

    #[inline]
    pub unsafe fn arg(argv: *const RawVal, idx: usize) -> RawVal {
        assert!(!argv.is_null(), "BEP-092 null argv pointer");
        unsafe { *argv.add(idx) }
    }

    #[inline]
    pub unsafe fn write_out(out: *mut RawVal, val: RawVal) {
        if !out.is_null() {
            unsafe { *out = val };
        }
    }

    #[inline]
    pub unsafe fn borrow_str<'a>(raw: RawVal) -> &'a str {
        let layout = value_layout(raw).expect("BEP-092 type mismatch: expected BAML string object");
        let ptr = value_as_raw_ptr(raw);
        match layout {
            ObjectLayout::SmallString => {
                let obj = unsafe { &*ptr.cast::<SmallStringObject>() };
                let len = usize::from(obj.len).min(SmallStringObject::MAX_LEN);
                unsafe { std::str::from_utf8_unchecked(&obj.text[..len]) }
            }
            ObjectLayout::String => {
                let obj = unsafe { &*ptr.cast::<StringObject>() };
                obj.text.as_deref().unwrap_or("")
            }
            ObjectLayout::StringSlice => {
                let obj = unsafe { &*ptr.cast::<StringSliceObject>() };
                let Some(shared) = obj.text.as_deref() else {
                    return "";
                };
                let start = obj.offset as usize;
                let end = start.saturating_add(obj.byte_len as usize);
                shared
                    .get(start..end)
                    .expect("invalid StringSliceObject UTF-8 bounds")
            }
            other => panic!("BEP-092 type mismatch: expected BAML string, got {other:?}"),
        }
    }

    /// Snapshots a BAML string into a 32-byte `BamlStr` (`NB-86`), safe to
    /// hold across `IN_NATIVE` / STW GC with zero heap allocation for `SmallString`.
    #[inline]
    pub unsafe fn snapshot_str_lease(raw: RawVal) -> BamlStr {
        let layout = value_layout(raw).expect("BEP-092 type mismatch: expected BAML string object");
        let ptr = value_as_raw_ptr(raw);
        match layout {
            ObjectLayout::SmallString => {
                let obj = unsafe { &*ptr.cast::<SmallStringObject>() };
                let len = obj.len.min(29);
                BamlStr(super::StrLeaseRepr::Inline { len, buf: obj.text })
            }
            ObjectLayout::String => {
                let obj = unsafe { &*ptr.cast::<StringObject>() };
                match &obj.text {
                    Some(shared) => BamlStr(super::StrLeaseRepr::Full(shared.clone())),
                    None => BamlStr::empty(),
                }
            }
            ObjectLayout::StringSlice => {
                let obj = unsafe { &*ptr.cast::<StringSliceObject>() };
                match &obj.text {
                    Some(shared) => BamlStr(super::StrLeaseRepr::Slice {
                        text: shared.clone(),
                        start: obj.offset,
                        len: obj.byte_len,
                    }),
                    None => BamlStr::empty(),
                }
            }
            other => panic!("BEP-092 type mismatch: expected BAML string, got {other:?}"),
        }
    }

    /// Back-compat alias kept for checked-in `std_*` glue crates.
    #[doc(hidden)]
    #[inline]
    pub unsafe fn snapshot_small_str(raw: RawVal) -> BamlStr {
        unsafe { snapshot_str_lease(raw) }
    }

    #[inline]
    pub unsafe fn str_char_len(raw: RawVal) -> usize {
        let layout = value_layout(raw).expect("BEP-092 type mismatch: expected BAML string object");
        let ptr = value_as_raw_ptr(raw);
        match layout {
            ObjectLayout::SmallString => unsafe { borrow_str(raw) }.chars().count(),
            ObjectLayout::String => {
                let obj = unsafe { &*ptr.cast::<StringObject>() };
                if obj.text.is_some() {
                    usize::try_from(obj.char_len).unwrap_or(0)
                } else {
                    0
                }
            }
            ObjectLayout::StringSlice => {
                let obj = unsafe { &*ptr.cast::<StringSliceObject>() };
                if obj.text.is_some() {
                    obj.char_len as usize
                } else {
                    0
                }
            }
            other => panic!("BEP-092 type mismatch: expected BAML string, got {other:?}"),
        }
    }

    #[inline]
    pub unsafe fn str_byte_len(raw: RawVal) -> usize {
        let layout = value_layout(raw).expect("BEP-092 type mismatch: expected BAML string object");
        let ptr = value_as_raw_ptr(raw);
        match layout {
            ObjectLayout::SmallString => {
                usize::from(unsafe { &*ptr.cast::<SmallStringObject>() }.len)
            }
            ObjectLayout::String => {
                let obj = unsafe { &*ptr.cast::<StringObject>() };
                if obj.text.is_some() {
                    usize::try_from(obj.byte_len).unwrap_or(0)
                } else {
                    0
                }
            }
            ObjectLayout::StringSlice => {
                let obj = unsafe { &*ptr.cast::<StringSliceObject>() };
                if obj.text.is_some() {
                    obj.byte_len as usize
                } else {
                    0
                }
            }
            other => panic!("BEP-092 type mismatch: expected BAML string, got {other:?}"),
        }
    }

    #[inline]
    pub unsafe fn borrow_bytes(raw: RawVal) -> BamlBytes {
        let layout = value_layout(raw);
        assert_eq!(
            layout,
            Some(ObjectLayout::Bytes),
            "BEP-092 type mismatch: expected BAML uint8array, got {layout:?}"
        );
        let ptr = value_as_raw_ptr(raw);
        let obj = unsafe { &*ptr.cast::<BytesObject>() };
        BamlBytes(obj.clone_arc())
    }

    #[inline]
    pub unsafe fn read_bigint_le_bytes(raw: RawVal) -> Vec<u8> {
        if let Some(i) = raw.as_int() {
            return i.to_le_bytes().to_vec();
        }
        let layout = value_layout(raw);
        assert_eq!(
            layout,
            Some(ObjectLayout::BigInt),
            "BEP-092 type mismatch: expected BAML bigint, got {layout:?}"
        );
        let ptr = value_as_raw_ptr(raw);
        let nn = NonNull::new(ptr.cast::<()>()).expect("null BigIntObject pointer");
        let obj = unsafe { ThinPtr::<BigIntObject>::from_addr(nn) };
        let count = usize::try_from(unsafe { *obj.as_ref().limb_count() }).unwrap_or(0);
        if count == 0 {
            return Vec::new();
        }
        let limbs = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(ptr), count) };
        let mut out = Vec::with_capacity(count * size_of::<u64>());
        for &limb in limbs {
            out.extend_from_slice(&limb.to_le_bytes());
        }
        out
    }

    #[inline]
    unsafe fn snapshot_array(raw: RawVal) -> (usize, Option<ThinPtr<ArrayStorageObject>>) {
        let layout = value_layout(raw);
        assert_eq!(
            layout,
            Some(ObjectLayout::Array),
            "BEP-092 type mismatch: expected BAML array, got {layout:?}"
        );
        let ptr = value_as_raw_ptr(raw);
        let arr = ptr.cast::<ArrayObject>();
        let packed = unsafe { atomic_load_u128_relaxed((&raw const (*arr).len).cast::<u128>()) };
        fence(Ordering::Acquire);
        #[allow(clippy::cast_possible_truncation)]
        let len = packed as usize;
        #[allow(clippy::cast_possible_truncation)]
        let storage_addr = (packed >> 64) as usize;
        let storage = NonNull::new(ptr::with_exposed_provenance_mut::<()>(storage_addr))
            .map(|nn| unsafe { ThinPtr::from_addr(nn) });
        (len, storage)
    }

    #[inline]
    pub unsafe fn array_len(raw: RawVal) -> usize {
        unsafe { snapshot_array(raw) }.0
    }

    #[inline]
    pub unsafe fn array_get(raw: RawVal, idx: usize) -> Option<RawVal> {
        let (len, storage) = unsafe { snapshot_array(raw) };
        if idx >= len {
            return None;
        }
        let st = storage?;
        let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
        Some(unsafe { (*data.add(idx)).get_relaxed() })
    }

    /// The first item of a list and how many there are, at one moment.
    pub(crate) unsafe fn array_items(raw: RawVal) -> (*const SharedValue, usize) {
        match unsafe { snapshot_array(raw) } {
            (len, Some(storage)) => {
                let storage = storage.addr().as_ptr().cast::<u8>();
                (unsafe { array_storage_data_ptr(storage) }, len)
            }
            (_, None) => (ptr::null(), 0),
        }
    }

    #[inline]
    unsafe fn map_object(raw: RawVal) -> *mut MapObject {
        let layout = value_layout(raw);
        assert_eq!(
            layout,
            Some(ObjectLayout::Map),
            "BEP-092 type mismatch: expected BAML map, got {layout:?}"
        );
        value_as_raw_ptr(raw).cast::<MapObject>()
    }

    #[inline]
    pub unsafe fn map_len(raw: RawVal) -> usize {
        let map = unsafe { map_object(raw) };
        unsafe { (&*(&raw const (*map).len).cast::<AtomicU32>()).load(Ordering::Relaxed) as usize }
    }

    /// Whether the map was declared with `string` keys.
    pub unsafe fn map_has_string_keys(raw: RawVal) -> bool {
        let key_type = unsafe { (*map_object(raw)).key_ty.as_ref() };
        matches!(key_type.ty, baml_type::RealizedTy::String)
    }

    /// The entries of a map in insertion order, read in place. The collector
    /// must not run while the iterator is in use.
    pub unsafe fn map_entries(raw: RawVal) -> MapEntries {
        unsafe { MapObject::entries(map_object(raw)) }
    }

    #[inline]
    pub unsafe fn take_owned<T: __FromRawVal>(ctx: *mut BamlCtx, raw: RawVal) -> T {
        unsafe { T::from_raw(ctx, raw) }
    }

    pub unsafe fn take_list_with<T>(
        ctx: *mut BamlCtx,
        raw: RawVal,
        f: impl Fn(*mut BamlCtx, RawVal) -> T,
    ) -> Vec<T> {
        let (len, storage) = unsafe { snapshot_array(raw) };
        let Some(st) = storage else {
            return Vec::new();
        };
        let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            let elem = unsafe { (*data.add(i)).get_relaxed() };
            out.push(f(ctx, elem));
        }
        out
    }

    pub unsafe fn alloc_list_typed_with<T>(
        ctx: *mut BamlCtx,
        elem_ty: RawVal,
        items: Vec<T>,
        f: impl Fn(*mut BamlCtx, T) -> RawVal,
    ) -> RawVal {
        let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
        let ty_slot = unsafe { ffi::baml_native_rt_push_root(ctx, &raw const elem_ty) };
        let mut slots = Vec::with_capacity(items.len());
        for item in items {
            let v = f(ctx, item);
            slots.push(unsafe { ffi::baml_native_rt_push_root(ctx, &raw const v) });
        }
        let mut live_ty = RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(ctx, ty_slot, &raw mut live_ty) };
        let mut raws = Vec::with_capacity(slots.len());
        for slot in slots {
            let mut v = RawVal::NULL;
            unsafe { ffi::baml_native_rt_get_root(ctx, slot, &raw mut v) };
            raws.push(v);
        }
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_typed_array(
                ctx,
                &raw const live_ty,
                raws.as_ptr(),
                raws.len(),
                &raw mut out,
            );
        }
        out
    }

    pub unsafe fn alloc_list_with<T>(
        ctx: *mut BamlCtx,
        items: Vec<T>,
        f: impl Fn(*mut BamlCtx, T) -> RawVal,
    ) -> RawVal {
        unsafe { alloc_list_typed_with(ctx, RawVal::NULL, items, f) }
    }

    pub unsafe fn take_map_with<K, V>(
        ctx: *mut BamlCtx,
        raw: RawVal,
        fk: impl Fn(*mut BamlCtx, RawVal) -> K,
        fv: impl Fn(*mut BamlCtx, RawVal) -> V,
    ) -> Vec<(K, V)> {
        let mut items = Vec::with_capacity(unsafe { map_len(raw) });
        items.extend(
            unsafe { map_entries(raw) }.map(|(key, value, _hash)| (fk(ctx, key), fv(ctx, value))),
        );
        items
    }

    pub unsafe fn alloc_map_typed_with<K, V>(
        ctx: *mut BamlCtx,
        key_ty: RawVal,
        val_ty: RawVal,
        entries: Vec<(K, V)>,
        fk: impl Fn(*mut BamlCtx, K) -> RawVal,
        fv: impl Fn(*mut BamlCtx, V) -> RawVal,
    ) -> RawVal {
        let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
        let kt_slot = unsafe { ffi::baml_native_rt_push_root(ctx, &raw const key_ty) };
        let vt_slot = unsafe { ffi::baml_native_rt_push_root(ctx, &raw const val_ty) };
        let mut k_slots = Vec::with_capacity(entries.len());
        let mut v_slots = Vec::with_capacity(entries.len());
        for (k, v) in entries {
            let kv = fk(ctx, k);
            k_slots.push(unsafe { ffi::baml_native_rt_push_root(ctx, &raw const kv) });
            let vv = fv(ctx, v);
            v_slots.push(unsafe { ffi::baml_native_rt_push_root(ctx, &raw const vv) });
        }
        let mut live_kty = RawVal::NULL;
        let mut live_vty = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_get_root(ctx, kt_slot, &raw mut live_kty);
            ffi::baml_native_rt_get_root(ctx, vt_slot, &raw mut live_vty);
        }
        let mut k_raws = Vec::with_capacity(k_slots.len());
        let mut v_raws = Vec::with_capacity(v_slots.len());
        for (&ks, &vs) in k_slots.iter().zip(v_slots.iter()) {
            let mut kr = RawVal::NULL;
            let mut vr = RawVal::NULL;
            unsafe {
                ffi::baml_native_rt_get_root(ctx, ks, &raw mut kr);
                ffi::baml_native_rt_get_root(ctx, vs, &raw mut vr);
            }
            k_raws.push(kr);
            v_raws.push(vr);
        }
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_typed_map(
                ctx,
                &raw const live_kty,
                &raw const live_vty,
                k_raws.as_ptr(),
                v_raws.as_ptr(),
                k_raws.len(),
                &raw mut out,
            );
        }
        out
    }

    pub unsafe fn alloc_map_with<K, V>(
        ctx: *mut BamlCtx,
        entries: Vec<(K, V)>,
        fk: impl Fn(*mut BamlCtx, K) -> RawVal,
        fv: impl Fn(*mut BamlCtx, V) -> RawVal,
    ) -> RawVal {
        unsafe { alloc_map_typed_with(ctx, RawVal::NULL, RawVal::NULL, entries, fk, fv) }
    }

    #[inline]
    pub unsafe fn tuple_len(raw: RawVal) -> usize {
        let layout = value_layout(raw);
        assert_eq!(
            layout,
            Some(ObjectLayout::Tuple),
            "BEP-092 type mismatch: expected BAML tuple, got {layout:?}"
        );
        let ptr = value_as_raw_ptr(raw);
        let nn = NonNull::new(ptr.cast::<()>()).expect("null TupleObject pointer");
        let tup = unsafe { ThinPtr::<TupleObject>::from_addr(nn) };
        unsafe { *tup.as_ref().len() as usize }
    }

    #[inline]
    pub unsafe fn tuple_get_opt(raw: RawVal, idx: usize) -> Option<RawVal> {
        let layout = value_layout(raw);
        assert_eq!(
            layout,
            Some(ObjectLayout::Tuple),
            "BEP-092 type mismatch: expected BAML tuple, got {layout:?}"
        );
        let ptr = value_as_raw_ptr(raw);
        let nn = NonNull::new(ptr.cast::<()>())?;
        let tup = unsafe { ThinPtr::<TupleObject>::from_addr(nn) };
        let len = unsafe { *tup.as_ref().len() as usize };
        if idx >= len {
            return None;
        }
        let slots = unsafe { tuple_data_ptr(ptr) };
        Some(unsafe { (*slots.add(idx)).value })
    }

    #[inline]
    pub unsafe fn tuple_get(raw: RawVal, idx: usize) -> RawVal {
        unsafe { tuple_get_opt(raw, idx) }
            .unwrap_or_else(|| panic!("BEP-092 tuple index {idx} out of bounds"))
    }

    #[inline]
    pub unsafe fn alloc_tuple_typed(
        ctx: *mut BamlCtx,
        elem_tys: &[RawVal],
        elems: &[RawVal],
    ) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_typed_tuple(
                ctx,
                elem_tys.as_ptr(),
                elems.as_ptr(),
                elems.len(),
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub unsafe fn alloc_tuple(ctx: *mut BamlCtx, elems: &[RawVal]) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_typed_tuple(
                ctx,
                std::ptr::null(),
                elems.as_ptr(),
                elems.len(),
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub unsafe fn instance_class_info<'a>(
        raw: RawVal,
    ) -> Option<(&'a str, Option<&'a str>, &'a str)> {
        if value_layout(raw) != Some(ObjectLayout::Instance) {
            return None;
        }
        let ptr = value_as_raw_ptr(raw);
        let nn = NonNull::new(ptr.cast::<()>())?;
        let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
        let cls_ptr: ThinPtr<ClassObject> = unsafe { *inst.as_ref().class() };
        let cls = unsafe { cls_ptr.as_ref() };
        let pkg_name: &'a str = match *cls.package() {
            Some(pkg_ptr) => {
                let pkg = unsafe {
                    &*pkg_ptr
                        .addr()
                        .as_ptr()
                        .cast::<bex2_heap_types::PackageObject>()
                };
                if matches!(pkg.kind, PackageKind::Language(LangPackage::Baml)) {
                    "baml"
                } else {
                    &pkg.claimed_name
                }
            }
            None => "",
        };
        let ns: Option<&'a str> = cls.namespace_path().as_deref();
        let name: &'a str = cls.name();
        Some((pkg_name, ns, name))
    }

    #[inline]
    pub unsafe fn is_instance_of_class(raw: RawVal, class_ptr: *const u8) -> bool {
        if class_ptr.is_null() {
            return false;
        }
        let cls_addr = match value_layout(raw) {
            Some(ObjectLayout::Instance) => {
                let Some(nn) = NonNull::new(value_as_raw_ptr(raw).cast::<()>()) else {
                    return false;
                };
                let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
                unsafe { *inst.as_ref().class() }
                    .addr()
                    .as_ptr()
                    .cast::<u8>()
            }
            Some(ObjectLayout::RustInstance) => {
                let Some(nn) = NonNull::new(value_as_raw_ptr(raw).cast::<()>()) else {
                    return false;
                };
                let inst = unsafe { ThinPtr::<RustInstanceObject>::from_addr(nn) };
                unsafe { *inst.as_ref().class() }
                    .addr()
                    .as_ptr()
                    .cast::<u8>()
            }
            _ => return false,
        };
        ptr::eq(cls_addr.cast_const(), class_ptr)
    }

    #[inline]
    pub unsafe fn is_enum_of(raw: RawVal, enum_ptr: *const u8) -> bool {
        if enum_ptr.is_null() || value_layout(raw) != Some(ObjectLayout::EnumVariant) {
            return false;
        }
        let ptr = value_as_raw_ptr(raw);
        let owner = unsafe { (*ptr.cast::<EnumVariantObject>()).owner }
            .addr()
            .as_ptr()
            .cast::<u8>();
        ptr::eq(owner.cast_const(), enum_ptr)
    }

    #[inline]
    pub unsafe fn root_slot<M: ?Sized>(root: &Root<'_, M>) -> usize {
        root.slot
    }

    #[inline]
    pub unsafe fn downcast_instance<M>(
        val: Ref<'_, Any>,
        class_ptr: *const u8,
    ) -> Option<Ref<'_, M>> {
        if class_ptr.is_null() {
            return None;
        }
        let raw = val.raw;
        let cls_addr = match value_layout(raw) {
            Some(ObjectLayout::Instance) => {
                let nn = NonNull::new(value_as_raw_ptr(raw).cast::<()>())?;
                let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
                unsafe { *inst.as_ref().class() }
                    .addr()
                    .as_ptr()
                    .cast::<u8>()
            }
            Some(ObjectLayout::RustInstance) => {
                let nn = NonNull::new(value_as_raw_ptr(raw).cast::<()>())?;
                let inst = unsafe { ThinPtr::<RustInstanceObject>::from_addr(nn) };
                unsafe { *inst.as_ref().class() }
                    .addr()
                    .as_ptr()
                    .cast::<u8>()
            }
            _ => return None,
        };
        ptr::eq(cls_addr.cast_const(), class_ptr).then(|| Ref::from_raw(raw))
    }

    #[inline]
    pub unsafe fn instance_get_field(raw: RawVal, idx: usize) -> RawVal {
        let layout = value_layout(raw);
        assert_eq!(
            layout,
            Some(ObjectLayout::Instance),
            "BEP-092 type mismatch: expected BAML class instance, got {layout:?}"
        );
        let ptr = value_as_raw_ptr(raw);
        let nn = NonNull::new(ptr.cast::<()>()).expect("null InstanceObject pointer");
        let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
        let inst_ref = unsafe { inst.as_ref() };
        let type_args = usize::from(*inst_ref.type_args());
        let fields = usize::from(*inst_ref.fields());
        assert!(
            idx < fields,
            "BEP-092 instance field index {idx} out of bounds (len {fields})"
        );
        let slots = unsafe { instance_slots_ptr(ptr) };
        unsafe { (*slots.add(type_args + idx)).get_relaxed() }
    }

    #[inline]
    pub unsafe fn instance_set_field(ctx: *mut BamlCtx, raw: RawVal, idx: usize, val: RawVal) {
        let layout = value_layout(raw);
        assert_eq!(
            layout,
            Some(ObjectLayout::Instance),
            "BEP-092 type mismatch: expected BAML class instance, got {layout:?}"
        );
        let ptr = value_as_raw_ptr(raw);
        let nn = NonNull::new(ptr.cast::<()>()).expect("null InstanceObject pointer");
        let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
        let inst_ref = unsafe { inst.as_ref() };
        let type_args = usize::from(*inst_ref.type_args());
        let fields = usize::from(*inst_ref.fields());
        assert!(
            idx < fields,
            "BEP-092 instance field index {idx} out of bounds (len {fields})"
        );
        let slots = unsafe { instance_slots_ptr(ptr) };
        let slot_ptr = unsafe { slots.add(type_args + idx) };
        unsafe { (*slot_ptr).store_pub_unbarriered(val) };
        if val.is_object() && !ctx.is_null() {
            unsafe {
                let ct_bias = *ctx
                    .cast::<u8>()
                    .add(CARD_TABLE_BIAS_OFFSET)
                    .cast::<*mut u8>();
                if !ct_bias.is_null() {
                    dirty_card_atomic(ct_bias, slot_ptr as usize);
                }
            }
        }
    }

    #[inline]
    pub unsafe fn alloc_instance_by_class(
        ctx: *mut BamlCtx,
        class_ptr: *const u8,
        fields: &[RawVal],
    ) -> RawVal {
        assert!(
            !class_ptr.is_null(),
            "BEP-092 null class descriptor pointer"
        );
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_instance_by_class(
                ctx,
                class_ptr,
                fields.as_ptr(),
                fields.len(),
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub unsafe fn enum_discriminant(raw: RawVal) -> i64 {
        let layout = value_layout(raw);
        assert_eq!(
            layout,
            Some(ObjectLayout::EnumVariant),
            "BEP-092 type mismatch: expected BAML enum variant, got {layout:?}"
        );
        let ptr = value_as_raw_ptr(raw);
        i64::from(unsafe { (*ptr.cast::<EnumVariantObject>()).index })
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    pub unsafe fn alloc_enum_by_ptr(enum_ptr: *const u8, discriminant: i64) -> RawVal {
        let nn = NonNull::new(enum_ptr.cast_mut().cast::<()>())
            .expect("BEP-092 null enum descriptor pointer");
        let en = unsafe { ThinPtr::<EnumObject>::from_addr(nn) };
        let variants = unsafe { en.as_ref().variants() };
        let idx = usize::try_from(discriminant)
            .unwrap_or_else(|_| panic!("BEP-092 negative enum discriminant {discriminant}"));
        let &ev = variants
            .get(idx)
            .unwrap_or_else(|| panic!("BEP-092 enum discriminant {idx} out of bounds"));
        let raw_tag = unsafe { ev.as_ref().type_tag }.raw();
        let tag = u32::try_from(raw_tag).map_or_else(
            |_| TruncatedTypeTag::from_raw(TAG_TRUNC_ENUM.raw() as u32),
            TruncatedTypeTag::from_raw,
        );
        unsafe { RawVal::object(tag, ev.cast::<Object>()) }
    }

    #[inline]
    pub unsafe fn root_mark(ctx: *mut BamlCtx) -> usize {
        unsafe { ffi::baml_native_rt_root_mark(ctx) }
    }

    #[inline]
    pub unsafe fn push_root_raw(ctx: *mut BamlCtx, raw: RawVal) -> usize {
        unsafe { ffi::baml_native_rt_push_root(ctx, &raw const raw) }
    }

    #[inline]
    pub unsafe fn get_root_raw(ctx: *mut BamlCtx, slot: usize) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(ctx, slot, &raw mut out) };
        out
    }

    #[inline]
    pub unsafe fn pop_roots_to(ctx: *mut BamlCtx, mark: usize) {
        unsafe { ffi::baml_native_rt_pop_roots_to(ctx, mark) };
    }

    #[inline]
    pub unsafe fn gc_ctx_ptr(gc: &super::Gc<'_>) -> *mut BamlCtx {
        gc.ctx
    }

    // ── Workspace-Internal Reflection Escape Hatch (used ONLY by `std_csv`) ─

    #[inline]
    pub unsafe fn raw_from_root<'s, M: ?Sized>(gc: &super::Gc<'s>, root: &Root<'s, M>) -> RawVal {
        gc.get_root_raw(root)
    }

    #[inline]
    pub unsafe fn push_any_root<'s>(gc: &mut super::Gc<'s>, raw: RawVal) -> Root<'s, Any> {
        gc.push_raw(raw)
    }

    #[inline]
    pub unsafe fn push_typed_root_unchecked<'s, M: ?Sized>(
        gc: &mut super::Gc<'s>,
        raw: RawVal,
    ) -> Root<'s, M> {
        gc.push_raw(raw)
    }

    #[inline]
    pub unsafe fn alloc_instance_with_class<'s>(
        gc: &mut super::Gc<'s>,
        class: ThinPtr<ClassObject>,
        fields: &[RawVal],
    ) -> Root<'s, Any> {
        let raw =
            unsafe { alloc_instance_by_class(gc.ctx, class.addr().as_ptr().cast::<u8>(), fields) };
        gc.push_raw(raw)
    }

    #[inline]
    pub unsafe fn type_object<'a, 's>(
        gc: &'a super::Gc<'s>,
        ty: Type<'s>,
    ) -> Option<&'a TypeObject> {
        let mut raw = RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(gc.ctx, ty.slot, &raw mut raw) };
        if value_layout(raw) != Some(ObjectLayout::Type) {
            return None;
        }
        let ptr = value_as_raw_ptr(raw);
        if ptr.is_null() {
            return None;
        }
        Some(unsafe { &*ptr.cast::<TypeObject>() })
    }

    // ── Rust Class Helpers ───────────────────────────────────────────────────

    /// The class of a `rust class` object.
    pub(crate) unsafe fn rust_instance_class(raw: RawVal) -> *const u8 {
        let object = NonNull::new(value_as_raw_ptr(raw).cast::<()>()).expect("null object");
        let object = unsafe { ThinPtr::<RustInstanceObject>::from_addr(object) };
        unsafe { *object.as_ref().class() }.addr().as_ptr().cast()
    }

    #[inline]
    pub(crate) unsafe fn rust_class_payload(
        raw: RawVal,
    ) -> (*const c_void, Option<&'static RustPayloadVTable>) {
        let layout = value_layout(raw);
        assert_eq!(
            layout,
            Some(ObjectLayout::RustInstance),
            "BEP-092 type mismatch: expected BAML rust class instance, got {layout:?}"
        );
        let ptr = value_as_raw_ptr(raw);
        let nn = NonNull::new(ptr.cast::<()>()).expect("null RustInstanceObject pointer");
        let inst = unsafe { ThinPtr::<RustInstanceObject>::from_addr(nn) };
        let payload = unsafe { inst.as_ref().payload() };
        (payload.data().cast_const(), payload.vtable())
    }

    #[inline]
    unsafe fn checked_rust_class_ptr<T: Send + Sync + 'static>(raw: RawVal) -> *const T {
        let (ptr, vtable) = unsafe { rust_class_payload(raw) };
        let vtable = vtable.expect("null rust class vtable");
        let expected = arc_payload_vtable::<T>();
        assert!(
            ptr::eq(vtable, expected) || (vtable.type_id)() == TypeId::of::<T>(),
            "rust class handle type mismatch"
        );
        assert!(!ptr.is_null(), "null rust class handle");
        ptr.cast::<T>()
    }

    #[inline]
    pub unsafe fn borrow_rust_class<'a, T: Send + Sync + 'static>(raw: RawVal) -> &'a T {
        let ptr = unsafe { checked_rust_class_ptr::<T>(raw) };
        unsafe { &*ptr }
    }

    #[inline]
    pub unsafe fn share_rust_class<T: Send + Sync + 'static>(raw: RawVal) -> Arc<T> {
        let ptr = unsafe { checked_rust_class_ptr::<T>(raw) };
        unsafe {
            Arc::increment_strong_count(ptr);
            Arc::from_raw(ptr)
        }
    }

    #[inline]
    pub unsafe fn box_rust_class_by_class<T: Send + Sync + 'static>(
        ctx: *mut BamlCtx,
        class_ptr: *const u8,
        value: T,
    ) -> RawVal {
        unsafe { box_rust_class_arc_by_class(ctx, class_ptr, Arc::new(value)) }
    }

    #[inline]
    pub unsafe fn box_rust_class_arc_by_class<T: Send + Sync + 'static>(
        ctx: *mut BamlCtx,
        class_ptr: *const u8,
        value: Arc<T>,
    ) -> RawVal {
        let raw_ptr = Arc::into_raw(value).cast_mut().cast::<c_void>();
        let vtable = arc_payload_vtable::<T>();
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_rust_class_by_class(
                ctx,
                class_ptr,
                raw_ptr,
                vtable,
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub unsafe fn alloc_instance_rooted_by_class<'s, M>(
        gc: &mut super::Gc<'s>,
        class_ptr: *const u8,
        fields: &[RawVal],
    ) -> Root<'s, M> {
        let raw = unsafe { alloc_instance_by_class(gc.ctx, class_ptr, fields) };
        gc.push_raw(raw)
    }

    #[inline]
    pub unsafe fn box_cloneable_rust_class_by_class<T: Clone + Send + Sync + 'static>(
        ctx: *mut BamlCtx,
        class_ptr: *const u8,
        value: T,
    ) -> RawVal {
        let raw_ptr = Arc::into_raw(Arc::new(value)).cast_mut().cast::<c_void>();
        let vtable = arc_payload_vtable_cloneable::<T>();
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_rust_class_by_class(
                ctx,
                class_ptr,
                raw_ptr,
                vtable,
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub unsafe fn alloc_rust_instance_by_class<'s, M, T: RustClassBacking<Marker = M>>(
        gc: &mut super::Gc<'s>,
        class_ptr: *const u8,
        value: T,
    ) -> Root<'s, M> {
        let raw = unsafe { box_rust_class_by_class(gc.ctx, class_ptr, value) };
        gc.push_raw(raw)
    }

    #[inline]
    pub unsafe fn box_eq_rust_class_by_class<
        T: PartialEq + std::hash::Hash + Send + Sync + 'static,
    >(
        ctx: *mut BamlCtx,
        class_ptr: *const u8,
        value: T,
    ) -> RawVal {
        let raw_ptr = Arc::into_raw(Arc::new(value)).cast_mut().cast::<c_void>();
        let vtable = arc_payload_vtable_eq::<T>();
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_rust_class_by_class(
                ctx,
                class_ptr,
                raw_ptr,
                vtable,
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub unsafe fn alloc_cloneable_rust_instance_by_class<
        's,
        M,
        T: RustClassBacking<Marker = M> + Clone,
    >(
        gc: &mut super::Gc<'s>,
        class_ptr: *const u8,
        value: T,
    ) -> Root<'s, M> {
        let raw = unsafe { box_cloneable_rust_class_by_class(gc.ctx, class_ptr, value) };
        gc.push_raw(raw)
    }

    #[inline]
    pub unsafe fn alloc_eq_rust_instance_by_class<
        's,
        M,
        T: RustClassBacking<Marker = M> + PartialEq + std::hash::Hash,
    >(
        gc: &mut super::Gc<'s>,
        class_ptr: *const u8,
        value: T,
    ) -> Root<'s, M> {
        let raw = unsafe { box_eq_rust_class_by_class(gc.ctx, class_ptr, value) };
        gc.push_raw(raw)
    }

    // ── Unwind-Safe Guards & Sync Shim Helpers (`NB-75`, `NB-86`) ────────────

    /// Unwind-safe RAII guard transitioning `RUNNING -> IN_NATIVE` on creation
    /// and `IN_NATIVE -> RUNNING` on drop (`NB-86`).
    pub struct NativeGuard {
        ctx: *mut BamlCtx,
    }

    impl NativeGuard {
        #[inline]
        pub unsafe fn enter(ctx: *mut BamlCtx) -> Self {
            unsafe { ffi::baml_native_rt_enter_native(ctx) };
            Self { ctx }
        }
    }

    impl Drop for NativeGuard {
        #[inline]
        fn drop(&mut self) {
            if !self.ctx.is_null() {
                unsafe { ffi::baml_native_rt_exit_native(self.ctx) };
            }
        }
    }

    /// What a Rust function that is not written yet unwinds with: its name.
    pub struct NotWritten(pub String);

    /// Raises the BAML panic for a Rust function that unwound with `payload`.
    unsafe fn throw_unwind(ctx: *mut BamlCtx, payload: Box<dyn std::any::Any + Send>) {
        let (message, is_todo) = if let Some(s) = payload.downcast_ref::<&str>() {
            ((*s).to_owned(), false)
        } else if let Some(s) = payload.downcast_ref::<String>() {
            (s.clone(), false)
        } else if let Some(NotWritten(name)) = payload.downcast_ref() {
            (format!("`{name}` isn't written yet"), true)
        } else {
            ("native Rust panic".to_owned(), false)
        };
        // The start of the panic of Tokio 1.x.
        let message = if message.starts_with("there is no reactor running") {
            "a Tokio library was used outside Tokio. In a `//rust:async` function, wrap that \
             code in `baml.tokio_spawn(async move { ... }).await`"
                .to_owned()
        } else {
            message
        };
        unsafe {
            // A deferred panic from before the unwind must not reach a later call.
            ffi::baml_native_rt_take_and_throw_deferred_panic(ptr::null_mut());
            ffi::baml_native_rt_throw_panic(ctx, message.as_ptr(), message.len(), is_todo);
        }
        bex2_heap_types::drop_panic(payload);
    }

    /// RAII guard restoring the worker GC root stack mark on exit or unwind (`NB-75`, `NB-92`).
    pub struct RootMarkGuard {
        ctx: *mut BamlCtx,
        mark: usize,
    }

    impl RootMarkGuard {
        #[inline]
        pub unsafe fn enter(ctx: *mut BamlCtx) -> Self {
            let mark = if ctx.is_null() {
                0
            } else {
                unsafe { ffi::baml_native_rt_root_mark(ctx) }
            };
            Self { ctx, mark }
        }
    }

    impl Drop for RootMarkGuard {
        #[inline]
        fn drop(&mut self) {
            if !self.ctx.is_null() {
                unsafe { ffi::baml_native_rt_pop_roots_to(self.ctx, self.mark) };
            }
        }
    }

    /// Catches any Rust unwind in a bare-scalar synchronous `extern "C"` shim and
    /// converts the panic into a BAML `UserPanic` without `RootMarkGuard` or `RawVal`
    /// boxing overhead.
    #[inline]
    pub unsafe fn catch_bare_scalar<R: Default>(ctx: *mut BamlCtx, f: impl FnOnce() -> R) -> R {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
            Ok(val) => {
                if unsafe { ffi::baml_native_rt_take_and_throw_deferred_panic(ctx) != 0 } {
                    R::default()
                } else {
                    val
                }
            }
            Err(payload) => {
                unsafe { throw_unwind(ctx, payload) };
                R::default()
            }
        }
    }

    /// Catches any Rust unwind in a synchronous `extern "C"` shim, restores the
    /// worker GC root mark, and converts the panic into a BAML `UserPanic` (`NB-75`, `NB-92`).
    #[inline]
    pub unsafe fn catch_sync(ctx: *mut BamlCtx, out: *mut RawVal, f: impl FnOnce()) {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
            f();
        })) {
            Ok(()) => {
                if unsafe { ffi::baml_native_rt_take_and_throw_deferred_panic(ctx) != 0 } {
                    unsafe { write_out(out, RawVal::NULL) };
                }
            }
            Err(payload) => unsafe {
                throw_unwind(ctx, payload);
                write_out(out, RawVal::NULL);
            },
        }
    }

    /// Catches any Rust unwind in an async-start `extern "C"` shim (`NB-75`, `NB-92`).
    #[inline]
    pub unsafe fn catch_async_start(
        ctx: *mut BamlCtx,
        f: impl FnOnce() -> *mut c_void,
    ) -> *mut c_void {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
            f()
        })) {
            Ok(op) => {
                if unsafe { ffi::baml_native_rt_take_and_throw_deferred_panic(ctx) != 0 } {
                    ptr::null_mut()
                } else {
                    op
                }
            }
            Err(payload) => {
                unsafe { throw_unwind(ctx, payload) };
                ptr::null_mut()
            }
        }
    }

    #[inline]
    pub unsafe fn write_owned<T: __ToRawVal>(ctx: *mut BamlCtx, out: *mut RawVal, val: T) {
        unsafe { write_out(out, val.to_raw(ctx)) };
    }

    #[inline]
    pub unsafe fn write_owned_result<T: __ToRawVal, E: __IntoThrownRawVal>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        res: Result<T, E>,
    ) {
        unsafe { write_raw_result(ctx, out, res, |c, v| v.to_raw(c)) };
    }

    #[inline]
    pub unsafe fn write_raw_result<T, E: __IntoThrownRawVal>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        res: Result<T, E>,
        to_raw: impl FnOnce(*mut BamlCtx, T) -> RawVal,
    ) {
        match res {
            Ok(val) => unsafe { write_out(out, to_raw(ctx, val)) },
            Err(err) => {
                let (err_raw, is_panic) = unsafe { err.into_thrown_raw(ctx) };
                unsafe {
                    ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic);
                    write_out(out, RawVal::NULL);
                }
            }
        }
    }

    #[inline]
    pub unsafe fn enter_gc<'s>(ctx: *mut BamlCtx) -> super::Gc<'s> {
        let mark = unsafe { ffi::baml_native_rt_root_mark(ctx) };
        super::Gc {
            ctx,
            mark,
            _inv: PhantomData,
        }
    }

    #[inline]
    pub unsafe fn finish_gc_sync<T: __ToRawVal, E: __IntoThrownRawVal>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        res: Result<T, E>,
    ) {
        unsafe { write_owned_result(ctx, out, res) };
    }

    #[inline]
    pub unsafe fn root<'s, M: ?Sized>(gc: &mut super::Gc<'s>, raw: RawVal) -> Root<'s, M> {
        gc.push_raw(raw)
    }

    #[inline]
    pub unsafe fn root_opt<'s, M: ?Sized>(
        gc: &mut super::Gc<'s>,
        raw: RawVal,
    ) -> Option<Root<'s, M>> {
        if raw.is_null() {
            None
        } else {
            Some(gc.push_raw(raw))
        }
    }

    #[inline]
    pub unsafe fn root_type<'s>(gc: &super::Gc<'s>, raw: RawVal) -> Type<'s> {
        let slot = unsafe { ffi::baml_native_rt_push_root(gc.ctx, &raw const raw) };
        Type::from_slot(slot)
    }

    #[inline]
    pub unsafe fn root_async<'s, M: ?Sized>(cx: &AsyncCx<'s>, raw: RawVal) -> AsyncRoot<'s, M> {
        let slot = unsafe {
            ffi::baml_native_rt_async_root_push(cx.op_ptr as *mut c_void, &raw const raw)
        };
        AsyncRoot::from_slot(slot)
    }

    #[inline]
    pub unsafe fn root_opt_async<'s, M: ?Sized>(
        cx: &AsyncCx<'s>,
        raw: RawVal,
    ) -> Option<AsyncRoot<'s, M>> {
        if raw.is_null() {
            None
        } else {
            Some(unsafe { root_async(cx, raw) })
        }
    }

    #[inline]
    pub unsafe fn root_type_async<'s>(cx: &AsyncCx<'s>, raw: RawVal) -> AsyncType<'s> {
        let slot = unsafe {
            ffi::baml_native_rt_async_root_push(cx.op_ptr as *mut c_void, &raw const raw)
        };
        AsyncType {
            slot,
            _marker: PhantomData,
        }
    }

    // ── C-ABI Waker Bridge (`NB-76`) ─────────────────────────────────────────

    const C_WAKER_VTABLE: RawWakerVTable = RawWakerVTable::new(
        c_waker_clone,
        c_waker_wake,
        c_waker_wake_by_ref,
        c_waker_drop,
    );

    unsafe fn c_waker_clone(data: *const ()) -> RawWaker {
        let cloned = unsafe { ffi::baml_native_rt_waker_clone(data.cast::<c_void>()) };
        RawWaker::new(cloned.cast::<()>(), &C_WAKER_VTABLE)
    }

    unsafe fn c_waker_wake(data: *const ()) {
        unsafe { ffi::baml_native_rt_waker_wake(data.cast::<c_void>()) };
    }

    unsafe fn c_waker_wake_by_ref(data: *const ()) {
        unsafe { ffi::baml_native_rt_waker_wake_by_ref(data.cast::<c_void>()) };
    }

    unsafe fn c_waker_drop(data: *const ()) {
        unsafe { ffi::baml_native_rt_waker_drop(data.cast::<c_void>()) };
    }

    /// Reconstructs a borrowed `ManuallyDrop<Waker>` for the duration of a
    /// single poll call without bumping refcount on the fast path (`NB-76`).
    #[inline]
    unsafe fn borrowed_waker(waker_data: *const c_void) -> ManuallyDrop<Waker> {
        ManuallyDrop::new(unsafe {
            Waker::from_raw(RawWaker::new(waker_data.cast::<()>(), &C_WAKER_VTABLE))
        })
    }

    /// Polls `fut` inside `PollCtxGuard` + `NativeGuard` + `catch_unwind`, then
    /// runs `on_ready` in `RUNNING` (also inside `catch_unwind`).
    unsafe fn drive_poll<F, Out>(
        fut: Pin<&mut F>,
        waker_data: *const c_void,
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        on_ready: impl FnOnce(Out) -> u64,
    ) -> u64
    where
        F: Future<Output = Out>,
    {
        let waker = unsafe { borrowed_waker(waker_data) };
        let mut cx = Context::from_waker(&waker);
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _poll_guard = PollCtxGuard::enter(ctx);
            let _native_guard = unsafe { NativeGuard::enter(ctx) };
            fut.poll(&mut cx)
        }));
        match polled {
            Ok(Poll::Pending) => {
                // Consume any deferred panic recorded during this poll before
                // yielding so it cannot leak to a different native call on this thread.
                if unsafe { ffi::baml_native_rt_take_and_throw_deferred_panic(ctx) != 0 } {
                    unsafe { write_out(out, RawVal::NULL) };
                    ASYNC_THREW
                } else {
                    ASYNC_WAIT
                }
            }
            Ok(Poll::Ready(val)) => {
                if unsafe { ffi::baml_native_rt_take_and_throw_deferred_panic(ctx) != 0 } {
                    unsafe { write_out(out, RawVal::NULL) };
                    return ASYNC_THREW;
                }
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _root_guard = unsafe { RootMarkGuard::enter(ctx) };
                    on_ready(val)
                })) {
                    Ok(status) => {
                        if unsafe { ffi::baml_native_rt_take_and_throw_deferred_panic(ctx) != 0 } {
                            unsafe { write_out(out, RawVal::NULL) };
                            ASYNC_THREW
                        } else {
                            status
                        }
                    }
                    Err(payload) => {
                        unsafe {
                            throw_unwind(ctx, payload);
                            write_out(out, RawVal::NULL);
                        }
                        ASYNC_THREW
                    }
                }
            }
            Err(payload) => {
                unsafe {
                    throw_unwind(ctx, payload);
                    write_out(out, RawVal::NULL);
                }
                ASYNC_THREW
            }
        }
    }

    // ── Direct-Poll Async Wrappers ───────────────────────────────────────────

    /// Stores an immediate synchronous completion result into `worker.ext.async_fast_result`
    /// and returns null (`op_ptr == null`) so compiled code skips `baml_rt_async_await`.
    #[inline]
    pub unsafe fn set_async_fast_result(ctx: *mut BamlCtx, val: RawVal) -> *mut c_void {
        unsafe { ffi::baml_native_rt_set_async_fast_result(ctx, &raw const val) }
    }

    /// Returns `true` if the active `BexTask` on `ctx` currently has its cancel flag set.
    #[inline]
    pub unsafe fn task_is_cancelled(ctx: *mut BamlCtx) -> bool {
        unsafe { ffi::baml_native_rt_task_is_cancelled(ctx) != 0 }
    }

    /// Allocates a BAML `uint8array` (`BytesObject`) directly from `bytes`.
    #[inline]
    pub unsafe fn alloc_bytes_raw(ctx: *mut BamlCtx, bytes: &[u8]) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_alloc_bytes(ctx, bytes.as_ptr(), bytes.len(), &raw mut out) };
        out
    }

    /// Allocates a `uint8array` of zeros. Panics if there is not enough memory.
    pub unsafe fn alloc_bytes_zeroed_raw(ctx: *mut BamlCtx, len: usize) -> RawVal {
        let mut out = RawVal::NULL;
        let is_done = unsafe { ffi::baml_native_rt_bytes_alloc_zeroed(ctx, len, &raw mut out) };
        assert!(is_done != 0, "cannot allocate {len} bytes");
        out
    }

    /// Sets an exception (or panic) on `ctx` and returns null (`op_ptr == null`).
    #[inline]
    pub unsafe fn set_exception_raw(
        ctx: *mut BamlCtx,
        err_raw: RawVal,
        is_panic: bool,
    ) -> *mut c_void {
        unsafe { ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic) };
        ptr::null_mut()
    }

    struct BoxedAsyncState<F, Extra> {
        fut: Pin<Box<F>>,
        extra: Extra,
    }

    unsafe extern "C" fn drop_boxed_state<S>(ptr: *mut c_void) {
        if !ptr.is_null() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                unsafe { drop(Box::from_raw(ptr.cast::<S>())) };
            }));
        }
    }

    #[inline]
    unsafe fn finish_async_result<T, E: __IntoThrownRawVal>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        res: Result<T, E>,
        encode: impl FnOnce(*mut BamlCtx, T) -> RawVal,
    ) -> u64 {
        match res {
            Ok(val) => {
                unsafe { write_out(out, encode(ctx, val)) };
                ASYNC_DONE
            }
            Err(err) => {
                let (err_raw, is_panic) = unsafe { err.into_thrown_raw(ctx) };
                unsafe {
                    ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic);
                    write_out(out, RawVal::NULL);
                }
                ASYNC_THREW
            }
        }
    }

    #[inline]
    unsafe fn poll_boxed_async<F, Extra, Out>(
        state_ptr: *mut c_void,
        waker_data: *const c_void,
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        on_ready: impl FnOnce(Extra, *mut BamlCtx, *mut RawVal, Out) -> u64,
    ) -> u64
    where
        F: Future<Output = Out>,
        Extra: Copy,
    {
        let state = unsafe { &mut *state_ptr.cast::<BoxedAsyncState<F, Extra>>() };
        let extra = state.extra;
        unsafe {
            drive_poll(state.fut.as_mut(), waker_data, ctx, out, |val| {
                on_ready(extra, ctx, out, val)
            })
        }
    }

    unsafe fn spawn_boxed_async<F, Extra, Out>(
        ctx: *mut BamlCtx,
        fut: F,
        extra: Extra,
        poll_fn: unsafe extern "C" fn(*mut c_void, *const c_void, *mut BamlCtx, *mut RawVal) -> u64,
    ) -> *mut c_void
    where
        F: Future<Output = Out> + Send + 'static,
        Extra: 'static,
    {
        let state = Box::new(BoxedAsyncState {
            fut: Box::pin(fut),
            extra,
        });
        unsafe {
            ffi::baml_native_rt_async_start(
                ctx,
                Box::into_raw(state).cast::<c_void>(),
                poll_fn,
                drop_boxed_state::<BoxedAsyncState<F, Extra>>,
            )
        }
    }

    pub unsafe fn spawn_owned_async<F, T>(ctx: *mut BamlCtx, fut: F) -> *mut c_void
    where
        F: Future<Output = T> + Send + 'static,
        T: __ToRawVal,
    {
        unsafe extern "C" fn poll_fn<F: Future<Output = T>, T: __ToRawVal>(
            s: *mut c_void,
            w: *const c_void,
            c: *mut BamlCtx,
            o: *mut RawVal,
        ) -> u64 {
            unsafe {
                poll_boxed_async::<F, (), T>(s, w, c, o, |(), ctx, out, val| {
                    write_out(out, val.to_raw(ctx));
                    ASYNC_DONE
                })
            }
        }
        unsafe { spawn_boxed_async(ctx, fut, (), poll_fn::<F, T>) }
    }

    pub unsafe fn spawn_owned_async_result<F, T, E>(ctx: *mut BamlCtx, fut: F) -> *mut c_void
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: __ToRawVal,
        E: __IntoThrownRawVal,
    {
        unsafe extern "C" fn poll_fn<
            F: Future<Output = Result<T, E>>,
            T: __ToRawVal,
            E: __IntoThrownRawVal,
        >(
            s: *mut c_void,
            w: *const c_void,
            c: *mut BamlCtx,
            o: *mut RawVal,
        ) -> u64 {
            unsafe {
                poll_boxed_async::<F, (), Result<T, E>>(s, w, c, o, |(), ctx, out, res| {
                    finish_async_result(ctx, out, res, |cx, v| v.to_raw(cx))
                })
            }
        }
        unsafe { spawn_boxed_async(ctx, fut, (), poll_fn::<F, T, E>) }
    }

    pub unsafe fn spawn_rust_class_async_result_by_class<F, T, E>(
        ctx: *mut BamlCtx,
        class_ptr: *const u8,
        fut: F,
    ) -> *mut c_void
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: Send + Sync + 'static,
        E: __IntoThrownRawVal,
    {
        unsafe extern "C" fn poll_fn<
            F: Future<Output = Result<T, E>>,
            T: Send + Sync + 'static,
            E: __IntoThrownRawVal,
        >(
            s: *mut c_void,
            w: *const c_void,
            c: *mut BamlCtx,
            o: *mut RawVal,
        ) -> u64 {
            unsafe {
                poll_boxed_async::<F, usize, Result<T, E>>(s, w, c, o, |cls, ctx, out, res| {
                    finish_async_result(ctx, out, res, |cx, v| {
                        box_rust_class_by_class(cx, cls as *const u8, v)
                    })
                })
            }
        }
        unsafe { spawn_boxed_async(ctx, fut, class_ptr as usize, poll_fn::<F, T, E>) }
    }

    pub unsafe fn spawn_owned_async_result_with<F, T, E>(
        ctx: *mut BamlCtx,
        fut: F,
        to_raw: fn(*mut BamlCtx, T) -> RawVal,
    ) -> *mut c_void
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: 'static,
        E: __IntoThrownRawVal,
    {
        unsafe extern "C" fn poll_fn<
            F: Future<Output = Result<T, E>>,
            T: 'static,
            E: __IntoThrownRawVal,
        >(
            s: *mut c_void,
            w: *const c_void,
            c: *mut BamlCtx,
            o: *mut RawVal,
        ) -> u64 {
            unsafe {
                poll_boxed_async::<F, fn(*mut BamlCtx, T) -> RawVal, Result<T, E>>(
                    s,
                    w,
                    c,
                    o,
                    |enc, ctx, out, res| finish_async_result(ctx, out, res, enc),
                )
            }
        }
        unsafe { spawn_boxed_async(ctx, fut, to_raw, poll_fn::<F, T, E>) }
    }

    struct GcAsyncState<F> {
        fut: Pin<Box<F>>,
        op_ptr: usize,
    }

    /// Allocates and links `NativeAsyncOp`, invokes `build` with `AsyncCx` to
    /// root arguments into `NativeAsyncOp::roots` and construct the future, and
    /// attaches the future to `NativeAsyncOp` (cleaning up on unwind).
    pub unsafe fn spawn_gc_async<Build, F, T, E>(ctx: *mut BamlCtx, build: Build) -> *mut c_void
    where
        Build: FnOnce(AsyncCx<'static>) -> F,
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: __AsyncToRawVal,
        E: __AsyncIntoThrownRawVal,
    {
        unsafe extern "C" fn poll_fn<F, T, E>(
            state_ptr: *mut c_void,
            waker_data: *const c_void,
            ctx: *mut BamlCtx,
            out: *mut RawVal,
        ) -> u64
        where
            F: Future<Output = Result<T, E>> + Send + 'static,
            T: __AsyncToRawVal,
            E: __AsyncIntoThrownRawVal,
        {
            let state = unsafe { &mut *state_ptr.cast::<GcAsyncState<F>>() };
            let op_ptr = state.op_ptr as *mut c_void;
            unsafe {
                drive_poll(state.fut.as_mut(), waker_data, ctx, out, |res| match res {
                    Ok(val) => {
                        write_out(out, val.async_to_raw(ctx, op_ptr));
                        ASYNC_DONE
                    }
                    Err(err) => {
                        let (err_raw, is_panic) = err.async_into_thrown_raw(ctx, op_ptr);
                        ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic);
                        write_out(out, RawVal::NULL);
                        ASYNC_THREW
                    }
                })
            }
        }

        struct OpDropGuard(*mut c_void);
        impl Drop for OpDropGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { ffi::baml_native_rt_async_drop(self.0) };
                }
            }
        }

        let op_ptr = unsafe {
            ffi::baml_native_rt_async_start(
                ctx,
                ptr::null_mut(),
                poll_fn::<F, T, E>,
                drop_boxed_state::<GcAsyncState<F>>,
            )
        };
        let mut guard = OpDropGuard(op_ptr);
        let cx = AsyncCx {
            op_ptr: op_ptr as usize,
            _inv: PhantomData,
        };
        let fut = build(cx);
        let state = Box::new(GcAsyncState {
            fut: Box::pin(fut),
            op_ptr: op_ptr as usize,
        });
        unsafe {
            ffi::baml_native_rt_async_set_fut(op_ptr, Box::into_raw(state).cast::<c_void>());
        }
        guard.0 = ptr::null_mut();
        op_ptr
    }
}

#[cfg(test)]
#[allow(clippy::cast_ptr_alignment)]
mod tests {
    use std::{
        alloc::{Layout, alloc_zeroed, dealloc},
        mem::size_of,
        ptr::{self, NonNull},
    };

    use bex2_heap_types::{
        ArrayObject, ArrayStorageObject, BigIntObject, BytesObject, EnumObject,
        EnumVariantAttributes, EnumVariantObject, InstanceObject, MapEntriesObject, MapObject,
        MapRecord, Object, ObjectLayout, RustInstanceData, RustInstanceObject, SharedStr,
        SharedValue, SmallStringObject, StringHash, StringObject, StringSliceObject, ThinPtr,
        TombstoneObject, TruncatedTypeTag, TupleObject, TupleSlot, TypeObject, TypeTag, Value,
        write_header,
    };
    use bex2_runtime as _;

    use super::{__glue::__FromRawVal as _, *};

    const TEST_OBJ_TAG: TruncatedTypeTag = TruncatedTypeTag::from_raw(5);

    const fn align_up_16(n: usize) -> usize {
        (n + 15) & !15
    }

    fn obj_val<T>(p: *const T) -> Value {
        unsafe {
            Value::object(
                TEST_OBJ_TAG,
                ThinPtr::<Object>::from_addr(NonNull::new_unchecked(p.cast_mut().cast())),
            )
        }
    }

    #[test]
    fn layout_and_str_lease_invariants() {
        assert_eq!(size_of::<__glue::RawVal>(), 16);
        assert_eq!(align_of::<__glue::RawVal>(), 16);
        assert_eq!(size_of::<BamlStr>(), 32);

        let small = SmallStringObject::new("héllo🌍").expect("small string fits");
        let small_val = obj_val(&raw const small);
        let s = unsafe { __glue::snapshot_str_lease(small_val) };
        assert_eq!(&*s, "héllo🌍");
        assert!(matches!(s.0, StrLeaseRepr::Inline { .. }));

        let text = "hello, 🌍 world from heap string longer than 29 bytes!";
        let shared = SharedStr::from(text);
        let heap_str = StringObject::new(
            StringHash::zero(),
            text.len() as u64,
            text.chars().count() as u64,
            Some(shared.clone()),
        );
        let heap_val = obj_val(&raw const heap_str);
        let hs = unsafe { __glue::snapshot_str_lease(heap_val) };
        assert_eq!(&*hs, text);
        assert!(matches!(hs.0, StrLeaseRepr::Full(_)));

        let slice_obj = StringSliceObject::new(StringHash::zero(), 4, 1, Some(shared), 7);
        let slice_val = obj_val(&raw const slice_obj);
        let ss = unsafe { __glue::snapshot_str_lease(slice_val) };
        assert_eq!(&*ss, "🌍");
        assert!(matches!(ss.0, StrLeaseRepr::Slice { .. }));
    }

    #[test]
    #[allow(clippy::unused_self, clippy::needless_borrow)]
    fn sync_gc_handles_are_not_send_or_sync() {
        // Compile-time + runtime check via trait-method vs inherent-method resolution:
        // `Probe<T>::is_send()` resolves to the inherent `true` method iff `T: Send`,
        // otherwise falls back to the trait `false` method.
        trait NotSend {
            fn is_send(&self) -> bool {
                false
            }
        }
        trait NotSync {
            fn is_sync(&self) -> bool {
                false
            }
        }
        struct Probe<T: ?Sized>(PhantomData<T>);
        impl<T: ?Sized> NotSend for &Probe<T> {}
        impl<T: ?Sized> NotSync for &Probe<T> {}
        #[allow(dead_code)]
        impl<T: Send + ?Sized> Probe<T> {
            fn is_send(&self) -> bool {
                true
            }
        }
        #[allow(dead_code)]
        impl<T: Sync + ?Sized> Probe<T> {
            fn is_sync(&self) -> bool {
                true
            }
        }

        // Send/Sync positive checks (same autoref path proves the probe returns `true` when Send/Sync!):
        assert!((&Probe::<AsyncCx<'_>>(PhantomData)).is_send());
        assert!(!(&Probe::<AsyncCx<'_>>(PhantomData)).is_sync());
        assert!((&Probe::<AsyncRoot<'_, Str>>(PhantomData)).is_send());
        assert!((&Probe::<AsyncRoot<'_, Str>>(PhantomData)).is_sync());
        assert!((&Probe::<AsyncType<'_>>(PhantomData)).is_send());
        assert!((&Probe::<AsyncType<'_>>(PhantomData)).is_sync());
        assert!((&Probe::<AsyncThrown<'_>>(PhantomData)).is_send());
        assert!((&Probe::<BamlBytes>(PhantomData)).is_send());
        assert!((&Probe::<BamlStr>(PhantomData)).is_send());

        // Strict !Send + !Sync negative checks (`NB-82`, `NB-85`, `NB-90`):
        assert!(!(&Probe::<Gc<'_>>(PhantomData)).is_send());
        assert!(!(&Probe::<Gc<'_>>(PhantomData)).is_sync());
        assert!(!(&Probe::<Root<'_, Str>>(PhantomData)).is_send());
        assert!(!(&Probe::<Root<'_, Str>>(PhantomData)).is_sync());
        assert!(!(&Probe::<Ref<'_, Str>>(PhantomData)).is_send());
        assert!(!(&Probe::<Ref<'_, Str>>(PhantomData)).is_sync());
        assert!(!(&Probe::<AsyncGc<'_, '_>>(PhantomData)).is_send());
        assert!(!(&Probe::<AsyncGc<'_, '_>>(PhantomData)).is_sync());
        assert!(!(&Probe::<ArrayBuilder<'_, Str>>(PhantomData)).is_send());
        assert!(!(&Probe::<MapBuilder<'_, Str, Any>>(PhantomData)).is_send());
        assert!(!(&Probe::<Type<'_>>(PhantomData)).is_send());
    }

    #[test]
    fn direct_string_and_bytes_reads() {
        let small = SmallStringObject::new("héllo🌍").expect("small string fits");
        let small_val = obj_val(&raw const small);
        assert_eq!(unsafe { __glue::borrow_str(small_val) }, "héllo🌍");
        assert_eq!(unsafe { __glue::str_char_len(small_val) }, 6);
        assert_eq!(unsafe { __glue::str_byte_len(small_val) }, "héllo🌍".len());

        let text = "hello, 🌍 world from heap string!";
        let shared = SharedStr::from(text);
        let heap_str = StringObject::new(
            StringHash::zero(),
            text.len() as u64,
            text.chars().count() as u64,
            Some(shared.clone()),
        );
        let heap_val = obj_val(&raw const heap_str);
        assert_eq!(unsafe { __glue::borrow_str(heap_val) }, text);
        assert_eq!(
            unsafe { __glue::str_char_len(heap_val) },
            text.chars().count()
        );
        assert_eq!(unsafe { __glue::str_byte_len(heap_val) }, text.len());

        let slice_obj = StringSliceObject::new(StringHash::zero(), 4, 1, Some(shared), 7);
        let slice_val = obj_val(&raw const slice_obj);
        assert_eq!(unsafe { __glue::borrow_str(slice_val) }, "🌍");
        assert_eq!(unsafe { __glue::str_char_len(slice_val) }, 1);
        assert_eq!(unsafe { __glue::str_byte_len(slice_val) }, 4);

        let bytes_obj = BytesObject::new(&[1_u8, 2, 3, 255]);
        let bytes_val = obj_val(&raw const bytes_obj);
        assert_eq!(
            &*unsafe { __glue::borrow_bytes(bytes_val) },
            &[1_u8, 2, 3, 255]
        );
    }

    #[test]
    fn strict_tag_mismatch_panics_instead_of_silent_defaults() {
        let res_int =
            std::panic::catch_unwind(|| unsafe { i64::from_raw(ptr::null_mut(), Value::NULL) });
        assert!(res_int.is_err(), "i64::from_raw(NULL) must panic");

        let res_f64 =
            std::panic::catch_unwind(|| unsafe { f64::from_raw(ptr::null_mut(), Value::int(1)) });
        assert!(res_f64.is_err(), "f64::from_raw(int) must panic");

        let res_bool =
            std::panic::catch_unwind(|| unsafe { bool::from_raw(ptr::null_mut(), Value::int(1)) });
        assert!(res_bool.is_err(), "bool::from_raw(int) must panic");

        let res_str = std::panic::catch_unwind(|| unsafe { __glue::borrow_str(Value::int(1)) });
        assert!(res_str.is_err(), "borrow_str(int) must panic");

        let res_bytes = std::panic::catch_unwind(|| unsafe { __glue::borrow_bytes(Value::NULL) });
        assert!(res_bytes.is_err(), "borrow_bytes(NULL) must panic");

        let res_enum =
            std::panic::catch_unwind(|| unsafe { __glue::enum_discriminant(Value::int(0)) });
        assert!(res_enum.is_err(), "enum_discriminant(int) must panic");
    }

    #[test]
    #[allow(clippy::items_after_statements)]
    fn direct_array_map_tuple_enum_instance_bigint_and_rust_class_reads() {
        let dummy_ty = unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::dangling()) };

        // ArrayObject + ArrayStorageObject
        let st_size = align_up_16(__glue::ARRAY_STORAGE_DATA_OFFSET + 3 * size_of::<SharedValue>());
        let st_layout = Layout::from_size_align(st_size, 16).unwrap();
        let st_raw = unsafe { alloc_zeroed(st_layout) };
        unsafe {
            write_header(st_raw, ObjectLayout::ArrayStorage);
            let prefix = ptr::slice_from_raw_parts_mut(st_raw.cast::<TombstoneObject>(), 0)
                as *mut ArrayStorageObject;
            (&raw mut (*prefix).capacity).write(3);
            let data = __glue::array_storage_data_ptr(st_raw);
            (*data.add(0)).store_pub_unbarriered(Value::int(10));
            (*data.add(1)).store_pub_unbarriered(Value::int(20));
            (*data.add(2)).store_pub_unbarriered(Value::int(30));
        }
        let st_ptr = unsafe {
            ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(st_raw.cast()))
        };
        let arr_obj = ArrayObject::new(dummy_ty, 3, st_ptr);
        let arr_val = obj_val(&raw const arr_obj);
        assert_eq!(unsafe { __glue::array_len(arr_val) }, 3);
        assert_eq!(
            unsafe { __glue::array_get(arr_val, 0) }.and_then(Value::as_int),
            Some(10)
        );
        assert_eq!(
            unsafe { __glue::array_get(arr_val, 2) }.and_then(Value::as_int),
            Some(30)
        );
        assert!(unsafe { __glue::array_get(arr_val, 3) }.is_none());
        assert_eq!(
            unsafe { Vec::<i64>::from_raw(ptr::null_mut(), arr_val) },
            vec![10, 20, 30]
        );
        unsafe { dealloc(st_raw, st_layout) };

        // MapObject + MapEntriesObject (with a deleted tombstone in the middle)
        let cap = 3usize;
        let me_size = align_up_16(
            bex2_heap::MAP_ENTRIES_RECORDS_OFFSET
                + cap * size_of::<MapRecord>()
                + cap * size_of::<u32>(),
        );
        let me_layout = Layout::from_size_align(me_size, 16).unwrap();
        let me_raw = unsafe { alloc_zeroed(me_layout) };
        unsafe {
            write_header(me_raw, ObjectLayout::MapEntries);
            let prefix = ptr::slice_from_raw_parts_mut(me_raw.cast::<TombstoneObject>(), 0)
                as *mut MapEntriesObject;
            (&raw mut (*prefix).capacity).write(cap as u64);
            let recs = (&raw mut (*prefix).records).cast::<MapRecord>();
            let hashes = recs.add(cap).cast::<u32>();
            recs.add(0).write(MapRecord {
                key: SharedValue::new(Value::int(1)),
                value: SharedValue::new(Value::int(100)),
            });
            hashes.add(0).write(11);
            recs.add(1).write(MapRecord {
                key: SharedValue::new(Value::NULL),
                value: SharedValue::new(Value::NULL),
            });
            hashes.add(1).write(0);
            recs.add(2).write(MapRecord {
                key: SharedValue::new(Value::int(2)),
                value: SharedValue::new(Value::int(200)),
            });
            hashes.add(2).write(22);
        }
        let me_ptr = unsafe {
            ThinPtr::<MapEntriesObject>::from_addr(NonNull::new_unchecked(me_raw.cast()))
        };
        let mut map_obj = MapObject::new(dummy_ty, dummy_ty, me_ptr);
        map_obj.len = 2;
        map_obj.used = 3;
        let map_val = obj_val(&raw const map_obj);
        assert_eq!(unsafe { __glue::map_len(map_val) }, 2);
        let entries: Vec<_> = unsafe { __glue::map_entries(map_val) }
            .map(|(k, v, hash)| (k.as_int(), v.as_int(), hash))
            .collect();
        assert_eq!(
            entries,
            [(Some(1), Some(100), 11), (Some(2), Some(200), 22)]
        );
        unsafe { dealloc(me_raw, me_layout) };

        // TupleObject
        let tup_size = align_up_16(__glue::TUPLE_DATA_OFFSET + 2 * size_of::<TupleSlot>());
        let tup_layout = Layout::from_size_align(tup_size, 16).unwrap();
        let tup_raw = unsafe { alloc_zeroed(tup_layout) };
        unsafe {
            write_header(tup_raw, ObjectLayout::Tuple);
            let prefix = ptr::slice_from_raw_parts_mut(tup_raw.cast::<TombstoneObject>(), 0)
                as *mut TupleObject;
            (&raw mut (*prefix).len).write(2);
            let slots = __glue::tuple_data_ptr(tup_raw);
            slots.add(0).write(TupleSlot {
                ty: dummy_ty,
                value: Value::int(7),
            });
            slots.add(1).write(TupleSlot {
                ty: dummy_ty,
                value: Value::boolean(true),
            });
        }
        let tup_val = obj_val(tup_raw);
        assert_eq!(unsafe { __glue::tuple_len(tup_val) }, 2);
        assert_eq!(
            unsafe { <(i64, bool)>::from_raw(ptr::null_mut(), tup_val) },
            (7, true)
        );
        unsafe { dealloc(tup_raw, tup_layout) };

        // EnumVariantObject + EnumObject
        let dummy_enum = unsafe { ThinPtr::<EnumObject>::from_addr(NonNull::dangling()) };
        let ev = EnumVariantObject::new(
            2,
            TypeTag::from_raw(99),
            dummy_enum,
            SharedStr::from("Blue"),
            None,
            EnumVariantAttributes {
                alias: None,
                json_rename: None,
                skip: false,
            },
            bex2_heap_types::ArenaList::empty(),
        );
        let ev_val = obj_val(&raw const ev);
        assert_eq!(unsafe { __glue::enum_discriminant(ev_val) }, 2);

        // InstanceObject (1 type arg + 2 fields)
        let inst_size = align_up_16(__glue::INSTANCE_SLOTS_OFFSET + 3 * size_of::<SharedValue>());
        let inst_layout = Layout::from_size_align(inst_size, 16).unwrap();
        let inst_raw = unsafe { alloc_zeroed(inst_layout) };
        unsafe {
            write_header(inst_raw, ObjectLayout::Instance);
            let prefix = ptr::slice_from_raw_parts_mut(inst_raw.cast::<TombstoneObject>(), 0)
                as *mut InstanceObject;
            (&raw mut (*prefix).type_args).write(1);
            (&raw mut (*prefix).fields).write(2);
            let slots = __glue::instance_slots_ptr(inst_raw);
            (*slots.add(0)).store_pub_unbarriered(Value::NULL);
            (*slots.add(1)).store_pub_unbarriered(Value::int(41));
            (*slots.add(2)).store_pub_unbarriered(Value::int(99));
        }
        let inst_val = obj_val(inst_raw);
        assert_eq!(
            unsafe { __glue::instance_get_field(inst_val, 0) }.as_int(),
            Some(41)
        );
        assert_eq!(
            unsafe { __glue::instance_get_field(inst_val, 1) }.as_int(),
            Some(99)
        );
        unsafe { __glue::instance_set_field(ptr::null_mut(), inst_val, 0, Value::int(42)) };
        assert_eq!(
            unsafe { __glue::instance_get_field(inst_val, 0) }.as_int(),
            Some(42)
        );
        unsafe { dealloc(inst_raw, inst_layout) };

        // BigIntObject
        let bi_size = align_up_16(__glue::BIGINT_LIMBS_OFFSET + 2 * size_of::<u64>());
        let bi_layout = Layout::from_size_align(bi_size, 16).unwrap();
        let bi_raw = unsafe { alloc_zeroed(bi_layout) };
        unsafe {
            write_header(bi_raw, ObjectLayout::BigInt);
            let prefix = ptr::slice_from_raw_parts_mut(bi_raw.cast::<TombstoneObject>(), 0)
                as *mut BigIntObject;
            (&raw mut (*prefix).limb_count).write(2);
            let limbs = __glue::bigint_limbs_ptr(bi_raw);
            limbs.add(0).write(0x0102_0304_0506_0708);
            limbs.add(1).write(0x1112_1314_1516_1718);
        }
        let bi_val = obj_val(bi_raw);
        let le = unsafe { __glue::read_bigint_le_bytes(bi_val) };
        assert_eq!(le.len(), 16);
        assert_eq!(&le[..8], &0x0102_0304_0506_0708_u64.to_le_bytes());
        assert_eq!(&le[8..], &0x1112_1314_1516_1718_u64.to_le_bytes());
        unsafe { dealloc(bi_raw, bi_layout) };

        // RustInstanceObject
        #[derive(Debug, PartialEq)]
        struct TestBacking(u64);
        let arc = Arc::new(TestBacking(0xDEAD_BEEF));
        let arc_raw = Arc::into_raw(arc).cast_mut().cast::<c_void>();
        let ri_size = align_up_16(__glue::RUST_INSTANCE_SLOTS_OFFSET);
        let ri_layout = Layout::from_size_align(ri_size, 16).unwrap();
        let ri_raw = unsafe { alloc_zeroed(ri_layout) };
        unsafe {
            write_header(ri_raw, ObjectLayout::RustInstance);
            let prefix = ptr::slice_from_raw_parts_mut(ri_raw.cast::<TombstoneObject>(), 0)
                as *mut RustInstanceObject;
            (&raw mut (*prefix).payload).write(RustInstanceData::new(
                arc_raw,
                Some(bex2_heap_types::arc_payload_vtable::<TestBacking>()),
            ));
        }
        let ri_val = obj_val(ri_raw);
        assert_eq!(
            unsafe { __glue::borrow_rust_class::<TestBacking>(ri_val) },
            &TestBacking(0xDEAD_BEEF)
        );
        let shared = unsafe { __glue::share_rust_class::<TestBacking>(ri_val) };
        assert_eq!(*shared, TestBacking(0xDEAD_BEEF));
        assert_eq!(Arc::strong_count(&shared), 2);
        drop(shared);
        unsafe {
            drop(Arc::from_raw(arc_raw.cast::<TestBacking>()));
            dealloc(ri_raw, ri_layout);
        }
    }

    #[test]
    fn bigint_smallstr_byteslease_and_json_ergonomics() {
        // BigInt helpers
        assert_eq!(BigInt::from(0_i64).to_i64(), Some(0));
        assert_eq!(BigInt::from(-42_i64).to_i64(), Some(-42));
        assert_eq!(BigInt::from(i64::MAX).to_i64(), Some(i64::MAX));
        assert_eq!(BigInt::from(i64::MIN).to_i64(), Some(i64::MIN));
        assert_eq!(BigInt::from(i128::MAX).to_i128(), Some(i128::MAX));
        assert_eq!(BigInt::from(i128::MIN).to_i128(), Some(i128::MIN));
        assert_eq!(BigInt::from(i128::MAX).to_i64(), None);
        assert_eq!(BigInt(vec![]).to_i64(), Some(0));
        assert_eq!(BigInt(vec![0xff]).to_i64(), Some(-1));
        assert_eq!(BigInt::from_i64(7).as_le_bytes(), &7_i64.to_le_bytes());

        // BamlStr ergonomic traits
        let s1 = BamlStr::from("hello");
        let s2 = BamlStr::from(String::from("hello"));
        assert_eq!(s1, s2);
        assert_eq!(s1, "hello");
        assert_eq!(s1, String::from("hello"));
        assert_eq!(format!("{s1}"), "hello");
        assert_eq!(String::from(s1.clone()), "hello");
        let mut map = std::collections::HashMap::new();
        map.insert(s1, 1);
        assert_eq!(map.get("hello"), Some(&1));

        // `catch_bare_scalar` passes return values through and catches unwinds cleanly.
        assert_eq!(
            unsafe { __glue::catch_bare_scalar(ptr::null_mut(), || 42_i64) },
            42
        );
        assert_eq!(
            unsafe { __glue::catch_bare_scalar::<i64>(ptr::null_mut(), || panic!("scalar-boom")) },
            0
        );

        // BamlBytes ergonomic traits
        let b1 = BamlBytes::from(&[1_u8, 2, 3][..]);
        let b2 = BamlBytes::from(vec![1_u8, 2, 3]);
        assert_eq!(b1, b2);
        assert_eq!(b1, &[1_u8, 2, 3][..]);
        assert_eq!(Vec::<u8>::from(b1), vec![1, 2, 3]);

        // Json enum + BigInt variant
        let j = Json::from(BigInt::from_i128(1_000_000_000_000_000_000_000_i128));
        assert_eq!(
            j.as_bigint().and_then(BigInt::to_i128),
            Some(1_000_000_000_000_000_000_000_i128)
        );
        assert!(!is_cancelled());
    }

    #[test]
    fn runtime_containers_cow_bytes_and_gc_rooted_type_survive_minor_gc() {
        use baml_type::RealizedTy;
        use bex2_abi::OSWorker;
        use bex2_heap::StackMaps;

        let mut worker = OSWorker::new_standalone(0, StackMaps::empty(), ptr::null());
        let ctx = ptr::from_mut(&mut *worker).cast::<BamlCtx>();

        // 1. Ergonomic Gc helpers + COW-safe Bytes mutation
        let mut gc = unsafe { __glue::enter_gc(ctx) };
        let i_root = gc.int(42);
        let f_root = gc.float(3.5);
        let b_root = gc.bool(true);
        assert_eq!(gc.to_owned::<i64>(&i_root), 42);
        assert_eq!(gc.to_owned::<f64>(&f_root).to_bits(), 3.5_f64.to_bits());
        assert!(gc.to_owned::<bool>(&b_root));

        let buf = gc.alloc_bytes_zeroed(4);
        assert_eq!(buf.get(&gc, 0), Some(0));
        assert_eq!(buf.get(&gc, 4), None);
        assert!(buf.set(&mut gc, 1, 0xAB));
        assert!(!buf.set(&mut gc, 4, 0xFF));
        let lease_before = gc.bytes(&buf);
        assert_eq!(&*lease_before, &[0, 0xAB, 0, 0]);
        // Mutating while `lease_before` is alive must COW rather than corrupt `lease_before`!
        assert!(buf.write_at(&mut gc, 2, &[0xCD, 0xEF]));
        assert!(!buf.write_at(&mut gc, 3, &[1, 2]));
        assert_eq!(&*lease_before, &[0, 0xAB, 0, 0]);
        assert_eq!(&*gc.bytes(&buf), &[0, 0xAB, 0xCD, 0xEF]);

        // 2. In-place Array & Map mutations
        let arr = gc.array_builder::<i64>(2).finish();
        arr.push_owned(&mut gc, 10_i64);
        arr.push_owned(&mut gc, 20_i64);
        let thirty = gc.int(30);
        assert!(arr.set(&mut gc, 1, thirty));
        let forty = gc.int(40);
        assert!(!arr.set(&mut gc, 99, forty));
        let popped = arr.pop(&mut gc).expect("non-empty pop");
        assert_eq!(gc.to_owned::<i64>(&popped), 30);
        arr.clear(&mut gc);
        assert!(arr.pop(&mut gc).is_none());

        let map = gc.map_builder::<Str, i64>(4).finish();
        let k = gc.alloc_str("k");
        let v = gc.int(7);
        map.set(&mut gc, &k, &v);
        let got = map.get(&mut gc, &k).expect("key present");
        assert_eq!(gc.to_owned::<i64>(&got), 7);
        let removed = map.remove(&mut gc, &k).expect("removed");
        assert_eq!(gc.to_owned::<i64>(&removed), 7);
        assert!(map.get(&mut gc, &k).is_none());
        map.set(&mut gc, &k, &v);
        map.clear(&mut gc);
        assert_eq!(gc.map_len(&map), 0);

        // 3. GC-rooted Type<'s> reflection surviving forced minor GC
        let list_ty_val = unsafe {
            let w = &mut *ctx.cast::<OSWorker>();
            let ty_ptr = w.alloc_type(None, RealizedTy::List(Box::new(RealizedTy::Int)));
            Value::object(TEST_OBJ_TAG, ty_ptr.cast())
        };
        let list_ty = unsafe { __glue::root_type(&gc, list_ty_val) };
        let map_ty_val = unsafe {
            let w = &mut *ctx.cast::<OSWorker>();
            let ty_ptr = w.alloc_type(
                None,
                RealizedTy::Map {
                    key: Box::new(RealizedTy::String),
                    value: Box::new(RealizedTy::Bool),
                },
            );
            Value::object(TEST_OBJ_TAG, ty_ptr.cast())
        };
        let map_ty = unsafe { __glue::root_type(&gc, map_ty_val) };

        // Force minor GC while `list_ty` and `map_ty` are live!
        unsafe { (*ctx.cast::<OSWorker>()).collect_minor(0) };

        assert_eq!(list_ty.kind(&gc), TypeKind::Array);
        assert_eq!(list_ty.display(&gc), "int[]");
        let elem_ty = list_ty.array_elem(&mut gc).expect("array elem type");
        unsafe { (*ctx.cast::<OSWorker>()).collect_minor(0) };
        assert_eq!(elem_ty.kind(&gc), TypeKind::Int);
        assert!(elem_ty.admits(&gc, &i_root));
        assert!(!elem_ty.admits(&gc, &b_root));

        let (k_ty, v_ty) = map_ty.map_kv(&mut gc).expect("map kv types");
        unsafe { (*ctx.cast::<OSWorker>()).collect_minor(0) };
        assert_eq!(k_ty.kind(&gc), TypeKind::String);
        assert_eq!(v_ty.kind(&gc), TypeKind::Bool);

        // 4. Typed `array_builder` / `map_builder` tag containers with their marker types
        let str_arr = gc.array_builder::<Str>(1).finish();
        let any_arr = gc.array_builder::<Any>(1).finish();
        let nested_arr = gc.array_builder::<Array<Str>>(1).finish();
        let str_bool_map = gc.map_builder::<Str, bool>(2).finish();
        let nested_map = gc.map_builder::<Str, Array<i64>>(2).finish();
        let opt_map = gc.map_builder::<Str, Option<Str>>(2).finish();

        // Force minor GC to verify `RootMarkGuard` kept nested/compound TypeObjects intact.
        unsafe { (*ctx.cast::<OSWorker>()).collect_minor(0) };

        assert!(
            list_ty.admits(&gc, &arr),
            "array_builder::<i64> must be int[]"
        );
        assert!(
            !list_ty.admits(&gc, &str_arr),
            "array_builder::<Str> must not match int[]"
        );
        assert!(
            !list_ty.admits(&gc, &any_arr),
            "array_builder::<Any> must remain unknown[]"
        );
        assert!(
            map_ty.admits(&gc, &str_bool_map),
            "map_builder::<Str, bool> must be map<string, bool>"
        );
        assert!(
            !map_ty.admits(&gc, &map),
            "map_builder::<Str, i64> must not match map<string, bool>"
        );

        let alloc_ty = |ty| -> Type<'_> {
            let val = unsafe {
                let w = &mut *ctx.cast::<OSWorker>();
                let ty_ptr = w.alloc_type(None, ty);
                Value::object(TEST_OBJ_TAG, ty_ptr.cast())
            };
            unsafe { __glue::root_type(&gc, val) }
        };
        let str_arr_ty = alloc_ty(RealizedTy::List(Box::new(RealizedTy::String)));
        let any_arr_ty = alloc_ty(RealizedTy::List(Box::new(RealizedTy::Unknown)));
        let nested_arr_ty = alloc_ty(RealizedTy::List(Box::new(RealizedTy::List(Box::new(
            RealizedTy::String,
        )))));
        let str_int_map_ty = alloc_ty(RealizedTy::Map {
            key: Box::new(RealizedTy::String),
            value: Box::new(RealizedTy::Int),
        });
        let nested_map_ty = alloc_ty(RealizedTy::Map {
            key: Box::new(RealizedTy::String),
            value: Box::new(RealizedTy::List(Box::new(RealizedTy::Int))),
        });
        let opt_map_ty = alloc_ty(RealizedTy::Map {
            key: Box::new(RealizedTy::String),
            value: Box::new(RealizedTy::optional(RealizedTy::String)),
        });

        assert!(str_arr_ty.admits(&gc, &str_arr));
        assert!(any_arr_ty.admits(&gc, &any_arr));
        assert!(nested_arr_ty.admits(&gc, &nested_arr));
        assert!(str_int_map_ty.admits(&gc, &map));
        assert!(nested_map_ty.admits(&gc, &nested_map));
        assert!(opt_map_ty.admits(&gc, &opt_map));

        drop(gc);
    }
}

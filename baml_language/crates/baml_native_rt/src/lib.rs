//! BEP-092 Rust native runtime API types and C-ABI glue helpers.
//!
//! Layered directly on [`baml_heap2_types`]: heap object reads and field writes
//! operate directly on `baml_heap2_types` objects with zero FFI overhead, while
//! runtime allocation, GC rooting, exception reporting, and direct-poll async
//! wakeups cross a narrow `extern "C"` boundary (`baml_native_rt_*`) exported
//! by `bex2_runtime` (or any compatible BAML runtime).

#![allow(
    unsafe_code,
    clippy::missing_safety_doc,
    clippy::not_unsafe_ptr_arg_deref
)]

use std::{
    any::Any as StdAny,
    convert::Infallible,
    ffi::c_void,
    future::Future,
    marker::PhantomData,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

pub use baml_heap2_types as heap;

/// 16-byte C-ABI value slot (`baml_heap2_types::Value`).
pub type RawVal = baml_heap2_types::Value;

/// Opaque runtime/worker context pointer passed across the BEP-092 C ABI (`*mut OSWorker`).
#[repr(C)]
pub struct BamlCtx {
    _private: [u8; 0],
}

/// Synchronous GC scope (`//rust:gc`).
///
/// Automatically restores the worker's GC root mark on drop.
pub struct Scope<'s> {
    ctx: usize,
    mark: usize,
    _marker: PhantomData<&'s mut ()>,
}

impl<'s> Scope<'s> {
    #[inline]
    pub(crate) fn ctx_ptr(&self) -> *mut BamlCtx {
        self.ctx as *mut BamlCtx
    }

    /// Reads the raw [`baml_heap2_types::Value`] currently stored in a rooted handle.
    #[inline]
    pub fn raw_value<M: ?Sized>(&self, root: &Root<'s, M>) -> baml_heap2_types::Value {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(self.ctx_ptr(), root.slot(), &raw mut out) };
        out
    }

    /// Pushes a raw [`baml_heap2_types::Value`] onto this scope's GC root stack.
    #[inline]
    pub fn root_value(&mut self, val: baml_heap2_types::Value) -> Root<'s, Any> {
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx_ptr(), &raw const val) };
        Root::from_slot(slot)
    }

    /// Borrows a rooted BAML `string` as `&str` with zero FFI overhead.
    ///
    /// Borrowing `&self` prevents allocating on this scope (and thus triggering
    /// a moving GC) while the returned `&str` is live.
    #[inline]
    pub fn str_as_str<'a>(&'a self, root: &Root<'s, Str>) -> &'a str {
        let raw = self.raw_value(root);
        __glue::borrow_str(raw)
    }

    /// Returns the Unicode scalar (`char`) length of a rooted BAML `string`
    /// (`O(1)` for heap strings/slices, `.chars().count()` for smol strings).
    #[inline]
    pub fn str_len(&self, root: &Root<'s, Str>) -> usize {
        let raw = self.raw_value(root);
        __glue::str_char_len(raw)
    }

    /// Returns the UTF-8 byte length of a rooted BAML `string`.
    #[inline]
    pub fn str_byte_len(&self, root: &Root<'s, Str>) -> usize {
        let raw = self.raw_value(root);
        __glue::str_byte_len(raw)
    }

    /// Allocates a BAML `string` from `s` and roots it in this scope.
    #[inline]
    pub fn alloc_str(&mut self, s: &str) -> Root<'s, Str> {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_string(self.ctx_ptr(), s.as_ptr(), s.len(), &raw mut out);
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Borrows a rooted BAML `uint8array` as `&[u8]` with zero FFI overhead.
    #[inline]
    pub fn bytes_as_slice<'a>(&'a self, root: &Root<'s, Bytes>) -> &'a [u8] {
        let raw = self.raw_value(root);
        __glue::borrow_bytes(raw)
    }

    /// Returns the byte length of a rooted BAML `uint8array`.
    #[inline]
    pub fn bytes_len(&self, root: &Root<'s, Bytes>) -> usize {
        self.bytes_as_slice(root).len()
    }

    /// Allocates a BAML `uint8array` from `bytes` and roots it in this scope.
    #[inline]
    pub fn alloc_bytes(&mut self, bytes: &[u8]) -> Root<'s, Bytes> {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_bytes(
                self.ctx_ptr(),
                bytes.as_ptr(),
                bytes.len(),
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Returns the length of a rooted BAML array with zero FFI overhead.
    #[inline]
    pub fn array_len<M: ?Sized>(&self, root: &Root<'s, Array<M>>) -> usize {
        __glue::array_len(self.raw_value(root))
    }

    /// Reads element `idx` from a rooted BAML array with zero FFI overhead.
    #[inline]
    pub fn array_get<M: ?Sized>(
        &self,
        root: &Root<'s, Array<M>>,
        idx: usize,
    ) -> Option<baml_heap2_types::Value> {
        __glue::array_get(self.raw_value(root), idx)
    }

    /// Allocates a BAML array initialized with `elems` and roots it in this scope.
    #[inline]
    pub fn alloc_array<M: ?Sized>(
        &mut self,
        elems: &[baml_heap2_types::Value],
    ) -> Root<'s, Array<M>> {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_array(
                self.ctx_ptr(),
                elems.as_ptr(),
                elems.len(),
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Returns the number of live entries in a rooted BAML map with zero FFI overhead.
    #[inline]
    pub fn map_len<K: ?Sized, V: ?Sized>(&self, root: &Root<'s, Map<K, V>>) -> usize {
        __glue::map_len(self.raw_value(root))
    }

    /// Reads the `idx`-th live `(key, value)` entry from a rooted BAML map with zero FFI overhead.
    #[inline]
    pub fn map_entry<K: ?Sized, V: ?Sized>(
        &self,
        root: &Root<'s, Map<K, V>>,
        idx: usize,
    ) -> Option<(baml_heap2_types::Value, baml_heap2_types::Value)> {
        __glue::map_entry(self.raw_value(root), idx)
    }

    /// Reads field `field_idx` from a rooted BAML class instance with zero FFI overhead.
    #[inline]
    pub fn instance_get_field<M: ?Sized>(
        &self,
        root: &Root<'s, M>,
        field_idx: usize,
    ) -> baml_heap2_types::Value {
        __glue::instance_get_field(self.raw_value(root), field_idx)
    }

    /// Stores `val` into field `field_idx` of a rooted BAML class instance with zero FFI overhead.
    #[inline]
    pub fn instance_set_field<M: ?Sized>(
        &self,
        root: &Root<'s, M>,
        field_idx: usize,
        val: baml_heap2_types::Value,
    ) {
        __glue::instance_set_field(self.raw_value(root), field_idx, val);
    }

    /// Returns the number of elements in a rooted BAML tuple with zero FFI overhead.
    #[inline]
    pub fn tuple_len(&self, root: &Root<'s, Any>) -> usize {
        __glue::tuple_len(self.raw_value(root))
    }

    /// Reads element `idx` from a rooted BAML tuple with zero FFI overhead.
    #[inline]
    pub fn tuple_get(&self, root: &Root<'s, Any>, idx: usize) -> Option<baml_heap2_types::Value> {
        __glue::tuple_get_opt(self.raw_value(root), idx)
    }
}

impl Drop for Scope<'_> {
    #[inline]
    fn drop(&mut self) {
        if self.ctx != 0 {
            unsafe { ffi::baml_native_rt_pop_roots_to(self.ctx as *mut BamlCtx, self.mark) };
        }
    }
}

/// Async GC scope (`//rust:gc` + `//rust:async`).
///
/// `Send` so `async fn` bodies taking `&mut AsyncScope<'s>` produce `Send` futures.
pub struct AsyncScope<'s> {
    ctx: usize,
    _marker: PhantomData<&'s mut ()>,
}

impl AsyncScope<'_> {
    #[inline]
    pub(crate) fn ctx_ptr(&self) -> *mut BamlCtx {
        self.ctx as *mut BamlCtx
    }
}

type MarkerFn<M> = fn() -> *const M;

/// Rooted handle to a BAML heap value of marker type `M`.
pub struct Root<'s, M: ?Sized> {
    slot: usize,
    _marker: PhantomData<(&'s (), MarkerFn<M>)>,
}

impl<M: ?Sized> Root<'_, M> {
    #[inline]
    pub(crate) const fn from_slot(slot: usize) -> Self {
        Self {
            slot,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub(crate) const fn slot(&self) -> usize {
        self.slot
    }
}

impl<M: ?Sized> std::fmt::Debug for Root<'_, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Root").field("slot", &self.slot).finish()
    }
}

/// Borrowed non-escaping view of a BAML heap value of marker type `M`.
pub struct Ref<'a, M: ?Sized> {
    _raw: RawVal,
    _marker: PhantomData<(&'a (), MarkerFn<M>)>,
}

/// Runtime type handle (passed for generic type parameters under `//rust:gc`).
#[derive(Clone, Copy, Debug)]
pub struct Type<'s> {
    raw: RawVal,
    _marker: PhantomData<&'s ()>,
}

/// Dynamic thrown value (for generic `throws E` / `throws unknown` under `//rust:gc`).
#[derive(Debug)]
pub struct Thrown<'s>(pub Root<'s, Any>);

/// Owned arbitrary-precision integer value (little-endian two's-complement bytes).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct BigInt(pub Vec<u8>);

// ── Marker ZSTs (BEP-092 pages/api.md) ───────────────────────────────────────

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

// ── Conversion Traits Across the BEP-092 C ABI ───────────────────────────────

/// Extracts an owned or scalar Rust value from a BAML [`RawVal`].
pub trait FromRawVal: Sized {
    fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self;
}

/// Converts a Rust value (owned, scalar, or rooted handle) into a BAML [`RawVal`].
pub trait ToRawVal {
    fn to_raw(self, ctx: *mut BamlCtx) -> RawVal;
}

/// Converts a Rust error or panic value into `(RawVal, is_panic)` for BAML unwinding.
pub trait IntoThrownRawVal {
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool);
}

impl FromRawVal for i64 {
    #[inline]
    fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
        raw.as_int().unwrap_or(0)
    }
}
impl ToRawVal for i64 {
    #[inline]
    fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
        RawVal::int(self)
    }
}
impl IntoThrownRawVal for i64 {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}

impl FromRawVal for f64 {
    #[inline]
    fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
        raw.as_float().unwrap_or(0.0)
    }
}
impl ToRawVal for f64 {
    #[inline]
    fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
        RawVal::float(self)
    }
}
impl IntoThrownRawVal for f64 {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}

impl FromRawVal for bool {
    #[inline]
    fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
        raw.as_bool().unwrap_or(false)
    }
}
impl ToRawVal for bool {
    #[inline]
    fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
        RawVal::bool(self)
    }
}
impl IntoThrownRawVal for bool {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}

impl FromRawVal for () {
    #[inline]
    fn from_raw(_ctx: *mut BamlCtx, _raw: RawVal) -> Self {}
}
impl ToRawVal for () {
    #[inline]
    fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
        RawVal::NULL
    }
}
impl IntoThrownRawVal for () {
    #[inline]
    fn into_thrown_raw(self, _ctx: *mut BamlCtx) -> (RawVal, bool) {
        (RawVal::NULL, false)
    }
}

impl FromRawVal for Infallible {
    #[inline]
    fn from_raw(_ctx: *mut BamlCtx, _raw: RawVal) -> Self {
        unreachable!("cannot decode a value of type `never`")
    }
}
impl ToRawVal for Infallible {
    #[inline]
    fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
        match self {}
    }
}
impl IntoThrownRawVal for Infallible {
    #[inline]
    fn into_thrown_raw(self, _ctx: *mut BamlCtx) -> (RawVal, bool) {
        match self {}
    }
}

impl FromRawVal for String {
    #[inline]
    fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
        __glue::borrow_str(raw).to_owned()
    }
}
impl ToRawVal for String {
    #[inline]
    fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_alloc_string(ctx, self.as_ptr(), self.len(), &raw mut out) };
        out
    }
}
impl IntoThrownRawVal for String {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}

impl FromRawVal for Vec<u8> {
    #[inline]
    fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
        __glue::borrow_bytes(raw).to_vec()
    }
}
impl ToRawVal for Vec<u8> {
    #[inline]
    fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_alloc_bytes(ctx, self.as_ptr(), self.len(), &raw mut out) };
        out
    }
}
impl IntoThrownRawVal for Vec<u8> {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}

impl FromRawVal for BigInt {
    #[inline]
    fn from_raw(_ctx: *mut BamlCtx, raw: RawVal) -> Self {
        Self(__glue::read_bigint_le_bytes(raw))
    }
}
impl ToRawVal for BigInt {
    #[inline]
    fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
        self.0.to_raw(ctx)
    }
}
impl IntoThrownRawVal for BigInt {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}

impl<T: FromRawVal> FromRawVal for Option<T> {
    #[inline]
    fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self {
        if raw.is_null() {
            None
        } else {
            Some(T::from_raw(ctx, raw))
        }
    }
}
impl<T: ToRawVal> ToRawVal for Option<T> {
    #[inline]
    fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
        match self {
            Some(v) => v.to_raw(ctx),
            None => RawVal::NULL,
        }
    }
}
impl<T: ToRawVal> IntoThrownRawVal for Option<T> {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}

impl<T: FromRawVal> FromRawVal for Vec<T> {
    fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self {
        __glue::take_list_with(ctx, raw, T::from_raw)
    }
}
impl<T: ToRawVal> ToRawVal for Vec<T> {
    fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
        let mark = unsafe { ffi::baml_native_rt_root_mark(ctx) };
        let mut slots = Vec::with_capacity(self.len());
        for item in self {
            let v = item.to_raw(ctx);
            slots.push(unsafe { ffi::baml_native_rt_push_root(ctx, &raw const v) });
        }
        let mut raws = Vec::with_capacity(slots.len());
        for slot in slots {
            let mut v = RawVal::NULL;
            unsafe { ffi::baml_native_rt_get_root(ctx, slot, &raw mut v) };
            raws.push(v);
        }
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_array(ctx, raws.as_ptr(), raws.len(), &raw mut out);
            ffi::baml_native_rt_pop_roots_to(ctx, mark);
        }
        out
    }
}
impl<T: ToRawVal> IntoThrownRawVal for Vec<T> {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}

impl<A: FromRawVal> FromRawVal for (A,) {
    fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self {
        let e0 = __glue::tuple_get(raw, 0);
        (A::from_raw(ctx, e0),)
    }
}
impl<A: ToRawVal> ToRawVal for (A,) {
    fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
        let e0 = self.0.to_raw(ctx);
        let elems = [e0];
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_alloc_tuple(ctx, elems.as_ptr(), elems.len(), &raw mut out) };
        out
    }
}

impl<A: FromRawVal, B: FromRawVal> FromRawVal for (A, B) {
    fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self {
        let e0 = __glue::tuple_get(raw, 0);
        let e1 = __glue::tuple_get(raw, 1);
        (A::from_raw(ctx, e0), B::from_raw(ctx, e1))
    }
}
impl<A: ToRawVal, B: ToRawVal> ToRawVal for (A, B) {
    fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
        let mark = unsafe { ffi::baml_native_rt_root_mark(ctx) };
        let v0 = self.0.to_raw(ctx);
        let s0 = unsafe { ffi::baml_native_rt_push_root(ctx, &raw const v0) };
        let v1 = self.1.to_raw(ctx);
        let s1 = unsafe { ffi::baml_native_rt_push_root(ctx, &raw const v1) };
        let mut r0 = RawVal::NULL;
        let mut r1 = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_get_root(ctx, s0, &raw mut r0);
            ffi::baml_native_rt_get_root(ctx, s1, &raw mut r1);
        }
        let elems = [r0, r1];
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_tuple(ctx, elems.as_ptr(), elems.len(), &raw mut out);
            ffi::baml_native_rt_pop_roots_to(ctx, mark);
        }
        out
    }
}
impl<A: ToRawVal> IntoThrownRawVal for (A,) {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}
impl<A: ToRawVal, B: ToRawVal> IntoThrownRawVal for (A, B) {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}

impl<M: ?Sized> ToRawVal for Root<'_, M> {
    #[inline]
    fn to_raw(self, ctx: *mut BamlCtx) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(ctx, self.slot, &raw mut out) };
        out
    }
}

impl<M: ?Sized> IntoThrownRawVal for Root<'_, M> {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.to_raw(ctx), false)
    }
}

impl ToRawVal for Type<'_> {
    #[inline]
    fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
        self.raw
    }
}

impl IntoThrownRawVal for Thrown<'_> {
    #[inline]
    fn into_thrown_raw(self, ctx: *mut BamlCtx) -> (RawVal, bool) {
        (self.0.to_raw(ctx), false)
    }
}

// ── External C-ABI Symbols Exported by `bex2_runtime` ────────────────────────

mod ffi {
    use std::ffi::c_void;

    use super::{BamlCtx, RawVal};

    pub(crate) type NativeAsyncPollFn = unsafe extern "C" fn(
        fut_ptr: *mut c_void,
        waker_cx: *mut c_void,
        ctx: *mut BamlCtx,
        out_val: *mut RawVal,
    ) -> u64;

    pub(crate) type NativeAsyncDropFn = unsafe extern "C" fn(fut_ptr: *mut c_void);

    unsafe extern "C" {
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
        pub(crate) fn baml_native_rt_alloc_array(
            ctx: *mut BamlCtx,
            elems: *const RawVal,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_alloc_map(
            ctx: *mut BamlCtx,
            keys: *const RawVal,
            vals: *const RawVal,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_alloc_tuple(
            ctx: *mut BamlCtx,
            elems: *const RawVal,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_alloc_enum(
            ctx: *mut BamlCtx,
            pkg_ptr: *const u8,
            pkg_len: usize,
            name_ptr: *const u8,
            name_len: usize,
            discriminant: i64,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_alloc_instance(
            ctx: *mut BamlCtx,
            pkg_ptr: *const u8,
            pkg_len: usize,
            name_ptr: *const u8,
            name_len: usize,
            fields: *const RawVal,
            len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_alloc_rust_class(
            ctx: *mut BamlCtx,
            pkg_ptr: *const u8,
            pkg_len: usize,
            name_ptr: *const u8,
            name_len: usize,
            owned_data: *mut c_void,
            drop_fn: unsafe extern "C" fn(*mut c_void),
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_root_mark(ctx: *mut BamlCtx) -> usize;
        pub(crate) fn baml_native_rt_push_root(ctx: *mut BamlCtx, val: *const RawVal) -> usize;
        pub(crate) fn baml_native_rt_get_root(ctx: *mut BamlCtx, slot: usize, out: *mut RawVal);
        pub(crate) fn baml_native_rt_pop_roots_to(ctx: *mut BamlCtx, mark: usize);
        pub(crate) fn baml_native_rt_set_exception(
            ctx: *mut BamlCtx,
            val: *const RawVal,
            is_panic: bool,
        );
        pub(crate) fn baml_native_rt_enter_native(ctx: *mut BamlCtx);
        pub(crate) fn baml_native_rt_exit_native(ctx: *mut BamlCtx);
        pub(crate) fn baml_native_rt_async_start(
            ctx: *mut BamlCtx,
            fut_ptr: *mut c_void,
            poll_fn: NativeAsyncPollFn,
            drop_fn: NativeAsyncDropFn,
        ) -> *mut c_void;
    }
}

// ── Hidden glue helpers called by generated `baml_glue_<pkg>_<crate>` & bindings ─

#[doc(hidden)]
#[allow(clippy::cast_ptr_alignment)]
pub mod __glue {
    use std::{
        ptr::{self, NonNull},
        sync::atomic::{AtomicU32, Ordering, fence},
    };

    use baml_heap2_types::{
        ArrayObject, ArrayStorageObject, BigIntObject, BytesObject, EnumVariantObject,
        InstanceObject, MapEntriesObject, MapObject, RustInstanceObject, SmolStringObject,
        StringObject, StringSliceObject, ThinPtr, TupleObject, atomic_load_u128_relaxed,
        atomic_load_value_relaxed, tag,
    };

    use super::{
        Arc, AsyncScope, BamlCtx, Context, FromRawVal, Future, IntoThrownRawVal, PhantomData, Pin,
        Poll, RawVal, Root, Scope, StdAny, ToRawVal, Type, c_void, ffi,
    };

    const ASYNC_DONE: u64 = 0;
    const ASYNC_WAIT: u64 = 1;
    const ASYNC_THREW: u64 = 2;

    type ErasedArc = Arc<dyn StdAny + Send + Sync>;

    unsafe extern "C" fn drop_boxed_erased_arc(data: *mut c_void) {
        if !data.is_null() {
            unsafe { drop(Box::from_raw(data.cast::<ErasedArc>())) };
        }
    }

    #[inline]
    pub fn arg(argv: *const RawVal, idx: usize) -> RawVal {
        if argv.is_null() {
            RawVal::NULL
        } else {
            unsafe { *argv.add(idx) }
        }
    }

    #[inline]
    pub fn write_out(out: *mut RawVal, val: RawVal) {
        if !out.is_null() {
            unsafe { *out = val };
        }
    }

    #[inline]
    pub fn borrow_str<'a>(raw: RawVal) -> &'a str {
        let ptr = raw.as_ptr_unchecked();
        if ptr.is_null() {
            return "";
        }
        match raw.type_id() {
            tag::SMOL_STRING => unsafe { &*ptr.cast::<SmolStringObject>() }.as_str(),
            tag::STRING => unsafe { &*ptr.cast::<StringObject>() }.as_str(),
            tag::STRING_SLICE => unsafe { &*ptr.cast::<StringSliceObject>() }.as_str(),
            _ => "",
        }
    }

    #[inline]
    pub fn str_char_len(raw: RawVal) -> usize {
        let ptr = raw.as_ptr_unchecked();
        if ptr.is_null() {
            return 0;
        }
        match raw.type_id() {
            tag::SMOL_STRING => unsafe { &*ptr.cast::<SmolStringObject>() }
                .as_str()
                .chars()
                .count(),
            tag::STRING => {
                let obj = unsafe { &*ptr.cast::<StringObject>() };
                if obj.text.is_some() {
                    usize::try_from(obj.char_len).unwrap_or(0)
                } else {
                    0
                }
            }
            tag::STRING_SLICE => {
                let obj = unsafe { &*ptr.cast::<StringSliceObject>() };
                if obj.text.is_some() {
                    obj.char_len as usize
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    #[inline]
    pub fn str_byte_len(raw: RawVal) -> usize {
        let ptr = raw.as_ptr_unchecked();
        if ptr.is_null() {
            return 0;
        }
        match raw.type_id() {
            tag::SMOL_STRING => usize::from(unsafe { &*ptr.cast::<SmolStringObject>() }.len),
            tag::STRING => {
                let obj = unsafe { &*ptr.cast::<StringObject>() };
                if obj.text.is_some() {
                    usize::try_from(obj.byte_len).unwrap_or(0)
                } else {
                    0
                }
            }
            tag::STRING_SLICE => {
                let obj = unsafe { &*ptr.cast::<StringSliceObject>() };
                if obj.text.is_some() {
                    obj.byte_len as usize
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    #[inline]
    pub fn borrow_bytes<'a>(raw: RawVal) -> &'a [u8] {
        let ptr = raw.as_ptr_unchecked();
        if raw.type_id() == tag::BYTES && !ptr.is_null() {
            unsafe { &*ptr.cast::<BytesObject>() }.as_slice()
        } else {
            &[]
        }
    }

    #[inline]
    pub fn read_bigint_le_bytes(raw: RawVal) -> Vec<u8> {
        match raw.type_id() {
            tag::BIGINT => {
                let ptr = raw.as_ptr_unchecked();
                let Some(nn) = NonNull::new(ptr.cast::<()>()) else {
                    return Vec::new();
                };
                let obj = unsafe { ThinPtr::<BigIntObject>::from_addr(nn) };
                let count = usize::try_from(unsafe { *obj.as_ref().limb_count() }).unwrap_or(0);
                if count == 0 {
                    return Vec::new();
                }
                let limbs =
                    unsafe { std::slice::from_raw_parts(BigIntObject::limbs_ptr_raw(ptr), count) };
                let mut out = Vec::with_capacity(count * size_of::<u64>());
                for &limb in limbs {
                    out.extend_from_slice(&limb.to_le_bytes());
                }
                out
            }
            tag::INT => raw.as_int().unwrap_or(0).to_le_bytes().to_vec(),
            _ => Vec::new(),
        }
    }

    #[inline]
    fn snapshot_array(raw: RawVal) -> (usize, Option<ThinPtr<ArrayStorageObject>>) {
        if raw.type_id() != tag::ARRAY {
            return (0, None);
        }
        let ptr = raw.as_ptr_unchecked();
        if ptr.is_null() {
            return (0, None);
        }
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
    pub fn array_len(raw: RawVal) -> usize {
        snapshot_array(raw).0
    }

    #[inline]
    pub fn array_get(raw: RawVal, idx: usize) -> Option<RawVal> {
        let (len, storage) = snapshot_array(raw);
        if idx >= len {
            return None;
        }
        let st = storage?;
        let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
        Some(unsafe { (*data.add(idx)).get_relaxed() })
    }

    #[inline]
    pub fn map_len(raw: RawVal) -> usize {
        if raw.type_id() != tag::MAP {
            return 0;
        }
        let ptr = raw.as_ptr_unchecked();
        if ptr.is_null() {
            return 0;
        }
        unsafe { (*ptr.cast::<MapObject>()).len as usize }
    }

    #[inline]
    pub fn map_entry(raw: RawVal, idx: usize) -> Option<(RawVal, RawVal)> {
        if raw.type_id() != tag::MAP {
            return None;
        }
        let ptr = raw.as_ptr_unchecked();
        if ptr.is_null() {
            return None;
        }
        let map = ptr.cast::<MapObject>();
        let entries_ptr = unsafe { (*map).entries }?;
        let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
        let cap = usize::try_from(unsafe { *entries_ptr.as_ref().capacity() }).unwrap_or(0);
        let used = (unsafe { (*map).used } as usize).min(cap);
        let records = unsafe { MapEntriesObject::records_ptr_raw(entries_raw) };
        let hashes = unsafe { MapEntriesObject::hashes_ptr_raw(entries_raw, cap) };
        let mut seen = 0usize;
        for i in 0..used {
            let h = unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
            if h != 0 {
                if seen == idx {
                    let rec = unsafe { &*records.add(i) };
                    return Some((rec.key.get_relaxed(), rec.value.get_relaxed()));
                }
                seen += 1;
            }
        }
        None
    }

    #[inline]
    pub fn take_owned<T: FromRawVal>(ctx: *mut BamlCtx, raw: RawVal) -> T {
        T::from_raw(ctx, raw)
    }

    pub fn take_list_with<T>(
        ctx: *mut BamlCtx,
        raw: RawVal,
        f: impl Fn(*mut BamlCtx, RawVal) -> T,
    ) -> Vec<T> {
        let (len, storage) = snapshot_array(raw);
        let Some(st) = storage else {
            return Vec::new();
        };
        let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            let elem = unsafe { (*data.add(i)).get_relaxed() };
            out.push(f(ctx, elem));
        }
        out
    }

    pub fn alloc_list_with<T>(
        ctx: *mut BamlCtx,
        items: Vec<T>,
        f: impl Fn(*mut BamlCtx, T) -> RawVal,
    ) -> RawVal {
        let mark = unsafe { ffi::baml_native_rt_root_mark(ctx) };
        let mut slots = Vec::with_capacity(items.len());
        for item in items {
            let v = f(ctx, item);
            slots.push(unsafe { ffi::baml_native_rt_push_root(ctx, &raw const v) });
        }
        let mut raws = Vec::with_capacity(slots.len());
        for slot in slots {
            let mut v = RawVal::NULL;
            unsafe { ffi::baml_native_rt_get_root(ctx, slot, &raw mut v) };
            raws.push(v);
        }
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_array(ctx, raws.as_ptr(), raws.len(), &raw mut out);
            ffi::baml_native_rt_pop_roots_to(ctx, mark);
        }
        out
    }

    pub fn take_map_with<K, V>(
        ctx: *mut BamlCtx,
        raw: RawVal,
        fk: impl Fn(*mut BamlCtx, RawVal) -> K,
        fv: impl Fn(*mut BamlCtx, RawVal) -> V,
    ) -> Vec<(K, V)> {
        if raw.type_id() != tag::MAP {
            return Vec::new();
        }
        let ptr = raw.as_ptr_unchecked();
        if ptr.is_null() {
            return Vec::new();
        }
        let map = ptr.cast::<MapObject>();
        let len = unsafe { (*map).len as usize };
        let Some(entries_ptr) = (unsafe { (*map).entries }) else {
            return Vec::new();
        };
        let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
        let cap = usize::try_from(unsafe { *entries_ptr.as_ref().capacity() }).unwrap_or(0);
        let used = (unsafe { (*map).used } as usize).min(cap);
        let records = unsafe { MapEntriesObject::records_ptr_raw(entries_raw) };
        let hashes = unsafe { MapEntriesObject::hashes_ptr_raw(entries_raw, cap) };
        let mut out = Vec::with_capacity(len);
        for i in 0..used {
            let h = unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
            if h != 0 {
                let rec = unsafe { &*records.add(i) };
                let k = rec.key.get_relaxed();
                let v = rec.value.get_relaxed();
                out.push((fk(ctx, k), fv(ctx, v)));
            }
        }
        out
    }

    pub fn alloc_map_with<K, V>(
        ctx: *mut BamlCtx,
        entries: Vec<(K, V)>,
        fk: impl Fn(*mut BamlCtx, K) -> RawVal,
        fv: impl Fn(*mut BamlCtx, V) -> RawVal,
    ) -> RawVal {
        let mark = unsafe { ffi::baml_native_rt_root_mark(ctx) };
        let mut k_slots = Vec::with_capacity(entries.len());
        let mut v_slots = Vec::with_capacity(entries.len());
        for (k, v) in entries {
            let kv = fk(ctx, k);
            k_slots.push(unsafe { ffi::baml_native_rt_push_root(ctx, &raw const kv) });
            let vv = fv(ctx, v);
            v_slots.push(unsafe { ffi::baml_native_rt_push_root(ctx, &raw const vv) });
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
            ffi::baml_native_rt_alloc_map(
                ctx,
                k_raws.as_ptr(),
                v_raws.as_ptr(),
                k_raws.len(),
                &raw mut out,
            );
            ffi::baml_native_rt_pop_roots_to(ctx, mark);
        }
        out
    }

    #[inline]
    pub fn tuple_len(raw: RawVal) -> usize {
        if raw.type_id() != tag::TUPLE {
            return 0;
        }
        let ptr = raw.as_ptr_unchecked();
        let Some(nn) = NonNull::new(ptr.cast::<()>()) else {
            return 0;
        };
        let tup = unsafe { ThinPtr::<TupleObject>::from_addr(nn) };
        unsafe { *tup.as_ref().len() as usize }
    }

    #[inline]
    pub fn tuple_get_opt(raw: RawVal, idx: usize) -> Option<RawVal> {
        if raw.type_id() != tag::TUPLE {
            return None;
        }
        let ptr = raw.as_ptr_unchecked();
        let nn = NonNull::new(ptr.cast::<()>())?;
        let tup = unsafe { ThinPtr::<TupleObject>::from_addr(nn) };
        let len = unsafe { *tup.as_ref().len() as usize };
        if idx >= len {
            return None;
        }
        let slots = unsafe { TupleObject::data_ptr_raw(ptr) };
        Some(unsafe { atomic_load_value_relaxed(&raw const (*slots.add(idx)).value) })
    }

    #[inline]
    pub fn tuple_get(raw: RawVal, idx: usize) -> RawVal {
        tuple_get_opt(raw, idx).unwrap_or(RawVal::NULL)
    }

    #[inline]
    pub fn alloc_tuple(ctx: *mut BamlCtx, elems: &[RawVal]) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_tuple(ctx, elems.as_ptr(), elems.len(), &raw mut out);
        }
        out
    }

    #[inline]
    pub fn set_exception(ctx: *mut BamlCtx, err_raw: RawVal, is_panic: bool) {
        unsafe { ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic) };
    }

    pub fn take_map<K: FromRawVal, V: FromRawVal>(ctx: *mut BamlCtx, raw: RawVal) -> Vec<(K, V)> {
        take_map_with(ctx, raw, K::from_raw, V::from_raw)
    }

    pub fn alloc_map<K: ToRawVal, V: ToRawVal>(ctx: *mut BamlCtx, entries: Vec<(K, V)>) -> RawVal {
        alloc_map_with(ctx, entries, |c, k| k.to_raw(c), |c, v| v.to_raw(c))
    }

    #[inline]
    pub fn instance_get_field(raw: RawVal, idx: usize) -> RawVal {
        if raw.type_id() != tag::INSTANCE {
            return RawVal::NULL;
        }
        let ptr = raw.as_ptr_unchecked();
        let Some(nn) = NonNull::new(ptr.cast::<()>()) else {
            return RawVal::NULL;
        };
        let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
        let inst_ref = unsafe { inst.as_ref() };
        let type_args = usize::from(*inst_ref.type_args());
        let total = type_args + usize::from(*inst_ref.fields());
        let slot_idx = type_args + idx;
        if slot_idx < total {
            let slots = unsafe { InstanceObject::slots_ptr_raw(ptr) };
            unsafe { (*slots.add(slot_idx)).get_relaxed() }
        } else {
            RawVal::NULL
        }
    }

    #[inline]
    pub fn instance_set_field(raw: RawVal, idx: usize, val: RawVal) {
        if raw.type_id() != tag::INSTANCE {
            return;
        }
        let ptr = raw.as_ptr_unchecked();
        let Some(nn) = NonNull::new(ptr.cast::<()>()) else {
            return;
        };
        let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
        let inst_ref = unsafe { inst.as_ref() };
        let type_args = usize::from(*inst_ref.type_args());
        let total = type_args + usize::from(*inst_ref.fields());
        let slot_idx = type_args + idx;
        if slot_idx < total {
            let slots = unsafe { InstanceObject::slots_ptr_raw(ptr) };
            unsafe { (*slots.add(slot_idx)).store_pub(val) };
        }
    }

    #[inline]
    pub fn alloc_instance(ctx: *mut BamlCtx, pkg: &str, name: &str, fields: &[RawVal]) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_instance(
                ctx,
                pkg.as_ptr(),
                pkg.len(),
                name.as_ptr(),
                name.len(),
                fields.as_ptr(),
                fields.len(),
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub fn enum_discriminant(raw: RawVal) -> i64 {
        let ptr = raw.as_ptr_unchecked();
        if raw.type_id() == tag::ENUM_VARIANT && !ptr.is_null() {
            i64::from(unsafe { (*ptr.cast::<EnumVariantObject>()).index })
        } else {
            0
        }
    }

    #[inline]
    pub fn alloc_enum(ctx: *mut BamlCtx, pkg: &str, name: &str, discriminant: i64) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_enum(
                ctx,
                pkg.as_ptr(),
                pkg.len(),
                name.as_ptr(),
                name.len(),
                discriminant,
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub fn root_mark(ctx: *mut BamlCtx) -> usize {
        unsafe { ffi::baml_native_rt_root_mark(ctx) }
    }

    #[inline]
    pub fn push_root_raw(ctx: *mut BamlCtx, raw: RawVal) -> usize {
        unsafe { ffi::baml_native_rt_push_root(ctx, &raw const raw) }
    }

    #[inline]
    pub fn get_root_raw(ctx: *mut BamlCtx, slot: usize) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(ctx, slot, &raw mut out) };
        out
    }

    #[inline]
    pub fn pop_roots_to(ctx: *mut BamlCtx, mark: usize) {
        unsafe { ffi::baml_native_rt_pop_roots_to(ctx, mark) };
    }

    #[inline]
    fn rust_class_ptr(raw: RawVal) -> *const c_void {
        if raw.type_id() != tag::RUST_INSTANCE {
            return ptr::null();
        }
        let ptr = raw.as_ptr_unchecked();
        let Some(nn) = NonNull::new(ptr.cast::<()>()) else {
            return ptr::null();
        };
        let inst = unsafe { ThinPtr::<RustInstanceObject>::from_addr(nn) };
        unsafe { inst.as_ref().payload().data.cast_const() }
    }

    #[inline]
    pub fn borrow_rust_class<'a, T: Send + Sync + 'static>(raw: RawVal) -> &'a T {
        let ptr = rust_class_ptr(raw);
        assert!(!ptr.is_null(), "null rust class handle");
        let arc_ref = unsafe { &*ptr.cast::<ErasedArc>() };
        arc_ref
            .downcast_ref::<T>()
            .expect("rust class handle type mismatch")
    }

    #[inline]
    pub fn share_rust_class<T: Send + Sync + 'static>(raw: RawVal) -> Arc<T> {
        let ptr = rust_class_ptr(raw);
        assert!(!ptr.is_null(), "null rust class handle");
        let cloned: ErasedArc = Arc::clone(unsafe { &*ptr.cast::<ErasedArc>() });
        cloned
            .downcast::<T>()
            .expect("rust class handle type mismatch")
    }

    #[inline]
    pub fn box_rust_class<T: Send + Sync + 'static>(
        ctx: *mut BamlCtx,
        pkg: &str,
        name: &str,
        val: T,
    ) -> RawVal {
        let erased: ErasedArc = Arc::new(val);
        let raw_ptr = Box::into_raw(Box::new(erased)).cast::<c_void>();
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_rust_class(
                ctx,
                pkg.as_ptr(),
                pkg.len(),
                name.as_ptr(),
                name.len(),
                raw_ptr,
                drop_boxed_erased_arc,
                &raw mut out,
            );
        }
        out
    }

    #[inline]
    pub fn write_owned<T: ToRawVal>(ctx: *mut BamlCtx, out: *mut RawVal, val: T) {
        write_out(out, val.to_raw(ctx));
    }

    #[inline]
    pub fn write_owned_result<T: ToRawVal, E: IntoThrownRawVal>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        res: Result<T, E>,
    ) {
        write_raw_result(ctx, out, res, |c, v| v.to_raw(c));
    }

    #[inline]
    pub fn write_raw_result<T, E: IntoThrownRawVal>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        res: Result<T, E>,
        to_raw: impl FnOnce(*mut BamlCtx, T) -> RawVal,
    ) {
        match res {
            Ok(val) => write_out(out, to_raw(ctx, val)),
            Err(err) => {
                let (err_raw, is_panic) = err.into_thrown_raw(ctx);
                unsafe { ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic) };
                write_out(out, RawVal::NULL);
            }
        }
    }

    #[inline]
    pub fn write_rust_class<T: Send + Sync + 'static>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        pkg: &str,
        name: &str,
        val: T,
    ) {
        write_out(out, box_rust_class(ctx, pkg, name, val));
    }

    #[inline]
    pub fn write_rust_class_result<T: Send + Sync + 'static, E: IntoThrownRawVal>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        pkg: &str,
        name: &str,
        res: Result<T, E>,
    ) {
        match res {
            Ok(val) => write_out(out, box_rust_class(ctx, pkg, name, val)),
            Err(err) => {
                let (err_raw, is_panic) = err.into_thrown_raw(ctx);
                unsafe { ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic) };
                write_out(out, RawVal::NULL);
            }
        }
    }

    #[inline]
    pub fn enter_scope<'s>(ctx: *mut BamlCtx) -> Scope<'s> {
        let mark = unsafe { ffi::baml_native_rt_root_mark(ctx) };
        Scope {
            ctx: ctx as usize,
            mark,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub fn enter_async_scope<'s>(ctx: *mut BamlCtx) -> AsyncScope<'s> {
        AsyncScope {
            ctx: ctx as usize,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub fn finish_gc_sync<T: ToRawVal, E: IntoThrownRawVal>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        res: Result<T, E>,
    ) {
        write_owned_result(ctx, out, res);
    }

    #[inline]
    pub fn root<'s, M: ?Sized>(cx: &Scope<'s>, raw: RawVal) -> Root<'s, M> {
        let slot = unsafe { ffi::baml_native_rt_push_root(cx.ctx_ptr(), &raw const raw) };
        Root::from_slot(slot)
    }

    #[inline]
    pub fn root_async<'s, M: ?Sized>(cx: &AsyncScope<'s>, raw: RawVal) -> Root<'s, M> {
        let slot = unsafe { ffi::baml_native_rt_push_root(cx.ctx_ptr(), &raw const raw) };
        Root::from_slot(slot)
    }

    #[inline]
    pub fn root_opt<'s, M: ?Sized>(cx: &Scope<'s>, raw: RawVal) -> Option<Root<'s, M>> {
        if raw.is_null() {
            None
        } else {
            Some(root(cx, raw))
        }
    }

    #[inline]
    pub fn root_opt_async<'s, M: ?Sized>(cx: &AsyncScope<'s>, raw: RawVal) -> Option<Root<'s, M>> {
        if raw.is_null() {
            None
        } else {
            Some(root_async(cx, raw))
        }
    }

    #[inline]
    pub fn root_type<'s>(_cx: &Scope<'s>, raw: RawVal) -> Type<'s> {
        Type {
            raw,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub fn root_type_async<'s>(_cx: &AsyncScope<'s>, raw: RawVal) -> Type<'s> {
        Type {
            raw,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub fn alloc_rust_instance<'s, M, T: Send + Sync + 'static>(
        cx: &mut Scope<'s>,
        pkg: &str,
        name: &str,
        value: T,
    ) -> Root<'s, M> {
        let raw = box_rust_class(cx.ctx_ptr(), pkg, name, value);
        root(cx, raw)
    }

    #[inline]
    #[allow(clippy::needless_pass_by_value)]
    pub fn get_rust_state<'s, M, T: Send + Sync + 'static>(
        cx: &Scope<'s>,
        instance: Root<'s, M>,
    ) -> &'s T {
        let raw = get_root_raw(cx.ctx_ptr(), instance.slot());
        borrow_rust_class::<T>(raw)
    }

    #[inline]
    #[allow(clippy::needless_pass_by_value)]
    pub fn share_rust_state<M, T: Send + Sync + 'static>(
        cx: &Scope<'_>,
        instance: Root<'_, M>,
    ) -> Arc<T> {
        let raw = get_root_raw(cx.ctx_ptr(), instance.slot());
        share_rust_class::<T>(raw)
    }

    // ── Direct-Poll Async Wrappers ───────────────────────────────────────────

    struct OwnedAsyncState<F> {
        fut: Pin<Box<F>>,
    }

    unsafe extern "C" fn drop_boxed_state<S>(ptr: *mut c_void) {
        if !ptr.is_null() {
            unsafe { drop(Box::from_raw(ptr.cast::<S>())) };
        }
    }

    pub fn spawn_owned_async<F, T>(ctx: *mut BamlCtx, fut: F) -> *mut c_void
    where
        F: Future<Output = T> + Send + 'static,
        T: ToRawVal,
    {
        unsafe extern "C" fn poll_fn<F, T>(
            state_ptr: *mut c_void,
            waker_cx: *mut c_void,
            ctx: *mut BamlCtx,
            out: *mut RawVal,
        ) -> u64
        where
            F: Future<Output = T> + Send + 'static,
            T: ToRawVal,
        {
            let state = unsafe { &mut *state_ptr.cast::<OwnedAsyncState<F>>() };
            let cx = unsafe { &mut *waker_cx.cast::<Context<'_>>() };
            unsafe { ffi::baml_native_rt_enter_native(ctx) };
            let polled = state.fut.as_mut().poll(cx);
            unsafe { ffi::baml_native_rt_exit_native(ctx) };
            match polled {
                Poll::Pending => ASYNC_WAIT,
                Poll::Ready(val) => {
                    write_out(out, val.to_raw(ctx));
                    ASYNC_DONE
                }
            }
        }

        let state = Box::new(OwnedAsyncState { fut: Box::pin(fut) });
        unsafe {
            ffi::baml_native_rt_async_start(
                ctx,
                Box::into_raw(state).cast::<c_void>(),
                poll_fn::<F, T>,
                drop_boxed_state::<OwnedAsyncState<F>>,
            )
        }
    }

    pub fn spawn_owned_async_result<F, T, E>(ctx: *mut BamlCtx, fut: F) -> *mut c_void
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: ToRawVal,
        E: IntoThrownRawVal,
    {
        unsafe extern "C" fn poll_fn<F, T, E>(
            state_ptr: *mut c_void,
            waker_cx: *mut c_void,
            ctx: *mut BamlCtx,
            out: *mut RawVal,
        ) -> u64
        where
            F: Future<Output = Result<T, E>> + Send + 'static,
            T: ToRawVal,
            E: IntoThrownRawVal,
        {
            let state = unsafe { &mut *state_ptr.cast::<OwnedAsyncState<F>>() };
            let cx = unsafe { &mut *waker_cx.cast::<Context<'_>>() };
            unsafe { ffi::baml_native_rt_enter_native(ctx) };
            let polled = state.fut.as_mut().poll(cx);
            unsafe { ffi::baml_native_rt_exit_native(ctx) };
            match polled {
                Poll::Pending => ASYNC_WAIT,
                Poll::Ready(Ok(val)) => {
                    write_out(out, val.to_raw(ctx));
                    ASYNC_DONE
                }
                Poll::Ready(Err(err)) => {
                    let (err_raw, is_panic) = err.into_thrown_raw(ctx);
                    unsafe {
                        ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic);
                    }
                    write_out(out, RawVal::NULL);
                    ASYNC_THREW
                }
            }
        }

        let state = Box::new(OwnedAsyncState { fut: Box::pin(fut) });
        unsafe {
            ffi::baml_native_rt_async_start(
                ctx,
                Box::into_raw(state).cast::<c_void>(),
                poll_fn::<F, T, E>,
                drop_boxed_state::<OwnedAsyncState<F>>,
            )
        }
    }

    struct RustClassAsyncState<F> {
        fut: Pin<Box<F>>,
        pkg: &'static str,
        name: &'static str,
    }

    pub fn spawn_rust_class_async<F, T>(
        ctx: *mut BamlCtx,
        pkg: &'static str,
        name: &'static str,
        fut: F,
    ) -> *mut c_void
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + Sync + 'static,
    {
        unsafe extern "C" fn poll_fn<F, T>(
            state_ptr: *mut c_void,
            waker_cx: *mut c_void,
            ctx: *mut BamlCtx,
            out: *mut RawVal,
        ) -> u64
        where
            F: Future<Output = T> + Send + 'static,
            T: Send + Sync + 'static,
        {
            let state = unsafe { &mut *state_ptr.cast::<RustClassAsyncState<F>>() };
            let cx = unsafe { &mut *waker_cx.cast::<Context<'_>>() };
            unsafe { ffi::baml_native_rt_enter_native(ctx) };
            let polled = state.fut.as_mut().poll(cx);
            unsafe { ffi::baml_native_rt_exit_native(ctx) };
            match polled {
                Poll::Pending => ASYNC_WAIT,
                Poll::Ready(val) => {
                    write_out(out, box_rust_class(ctx, state.pkg, state.name, val));
                    ASYNC_DONE
                }
            }
        }

        let state = Box::new(RustClassAsyncState {
            fut: Box::pin(fut),
            pkg,
            name,
        });
        unsafe {
            ffi::baml_native_rt_async_start(
                ctx,
                Box::into_raw(state).cast::<c_void>(),
                poll_fn::<F, T>,
                drop_boxed_state::<RustClassAsyncState<F>>,
            )
        }
    }

    pub fn spawn_rust_class_async_result<F, T, E>(
        ctx: *mut BamlCtx,
        pkg: &'static str,
        name: &'static str,
        fut: F,
    ) -> *mut c_void
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: Send + Sync + 'static,
        E: IntoThrownRawVal,
    {
        unsafe extern "C" fn poll_fn<F, T, E>(
            state_ptr: *mut c_void,
            waker_cx: *mut c_void,
            ctx: *mut BamlCtx,
            out: *mut RawVal,
        ) -> u64
        where
            F: Future<Output = Result<T, E>> + Send + 'static,
            T: Send + Sync + 'static,
            E: IntoThrownRawVal,
        {
            let state = unsafe { &mut *state_ptr.cast::<RustClassAsyncState<F>>() };
            let cx = unsafe { &mut *waker_cx.cast::<Context<'_>>() };
            unsafe { ffi::baml_native_rt_enter_native(ctx) };
            let polled = state.fut.as_mut().poll(cx);
            unsafe { ffi::baml_native_rt_exit_native(ctx) };
            match polled {
                Poll::Pending => ASYNC_WAIT,
                Poll::Ready(Ok(val)) => {
                    write_out(out, box_rust_class(ctx, state.pkg, state.name, val));
                    ASYNC_DONE
                }
                Poll::Ready(Err(err)) => {
                    let (err_raw, is_panic) = err.into_thrown_raw(ctx);
                    unsafe {
                        ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic);
                    }
                    write_out(out, RawVal::NULL);
                    ASYNC_THREW
                }
            }
        }

        let state = Box::new(RustClassAsyncState {
            fut: Box::pin(fut),
            pkg,
            name,
        });
        unsafe {
            ffi::baml_native_rt_async_start(
                ctx,
                Box::into_raw(state).cast::<c_void>(),
                poll_fn::<F, T, E>,
                drop_boxed_state::<RustClassAsyncState<F>>,
            )
        }
    }

    struct OwnedAsyncWithState<F, T> {
        fut: Pin<Box<F>>,
        to_raw: fn(*mut BamlCtx, T) -> RawVal,
    }

    pub fn spawn_owned_async_with<F, T>(
        ctx: *mut BamlCtx,
        fut: F,
        to_raw: fn(*mut BamlCtx, T) -> RawVal,
    ) -> *mut c_void
    where
        F: Future<Output = T> + Send + 'static,
        T: 'static,
    {
        unsafe extern "C" fn poll_fn<F, T>(
            state_ptr: *mut c_void,
            waker_cx: *mut c_void,
            ctx: *mut BamlCtx,
            out: *mut RawVal,
        ) -> u64
        where
            F: Future<Output = T> + Send + 'static,
            T: 'static,
        {
            let state = unsafe { &mut *state_ptr.cast::<OwnedAsyncWithState<F, T>>() };
            let cx = unsafe { &mut *waker_cx.cast::<Context<'_>>() };
            unsafe { ffi::baml_native_rt_enter_native(ctx) };
            let polled = state.fut.as_mut().poll(cx);
            unsafe { ffi::baml_native_rt_exit_native(ctx) };
            match polled {
                Poll::Pending => ASYNC_WAIT,
                Poll::Ready(val) => {
                    write_out(out, (state.to_raw)(ctx, val));
                    ASYNC_DONE
                }
            }
        }

        let state = Box::new(OwnedAsyncWithState {
            fut: Box::pin(fut),
            to_raw,
        });
        unsafe {
            ffi::baml_native_rt_async_start(
                ctx,
                Box::into_raw(state).cast::<c_void>(),
                poll_fn::<F, T>,
                drop_boxed_state::<OwnedAsyncWithState<F, T>>,
            )
        }
    }

    pub fn spawn_owned_async_result_with<F, T, E>(
        ctx: *mut BamlCtx,
        fut: F,
        to_raw: fn(*mut BamlCtx, T) -> RawVal,
    ) -> *mut c_void
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: 'static,
        E: IntoThrownRawVal,
    {
        unsafe extern "C" fn poll_fn<F, T, E>(
            state_ptr: *mut c_void,
            waker_cx: *mut c_void,
            ctx: *mut BamlCtx,
            out: *mut RawVal,
        ) -> u64
        where
            F: Future<Output = Result<T, E>> + Send + 'static,
            T: 'static,
            E: IntoThrownRawVal,
        {
            let state = unsafe { &mut *state_ptr.cast::<OwnedAsyncWithState<F, T>>() };
            let cx = unsafe { &mut *waker_cx.cast::<Context<'_>>() };
            unsafe { ffi::baml_native_rt_enter_native(ctx) };
            let polled = state.fut.as_mut().poll(cx);
            unsafe { ffi::baml_native_rt_exit_native(ctx) };
            match polled {
                Poll::Pending => ASYNC_WAIT,
                Poll::Ready(Ok(val)) => {
                    write_out(out, (state.to_raw)(ctx, val));
                    ASYNC_DONE
                }
                Poll::Ready(Err(err)) => {
                    let (err_raw, is_panic) = err.into_thrown_raw(ctx);
                    unsafe {
                        ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic);
                    }
                    write_out(out, RawVal::NULL);
                    ASYNC_THREW
                }
            }
        }

        let state = Box::new(OwnedAsyncWithState {
            fut: Box::pin(fut),
            to_raw,
        });
        unsafe {
            ffi::baml_native_rt_async_start(
                ctx,
                Box::into_raw(state).cast::<c_void>(),
                poll_fn::<F, T, E>,
                drop_boxed_state::<OwnedAsyncWithState<F, T>>,
            )
        }
    }

    pub fn spawn_gc_async<F, T, E>(ctx: *mut BamlCtx, fut: F) -> *mut c_void
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: ToRawVal,
        E: IntoThrownRawVal,
    {
        spawn_owned_async_result(ctx, fut)
    }
}

#[cfg(test)]
#[allow(clippy::cast_ptr_alignment)]
mod tests {
    use std::{
        alloc::{Layout, alloc_zeroed, dealloc},
        ptr::{self, NonNull},
    };

    use baml_heap2_types::{
        ArrayObject, ArrayStorageObject, BigIntObject, BytesObject, EnumObject,
        EnumVariantAttributes, EnumVariantObject, InstanceObject, MapEntriesObject, MapObject,
        MapRecord, ObjectHeader, ObjectLayout, RustInstanceData, RustInstanceObject, SharedStr,
        SharedValue, SmolStringObject, StringObject, StringSliceObject, ThinArc, ThinPtr,
        TombstoneObject, TupleObject, TupleSlot, TypeTag, Value, tag,
    };

    use super::*;

    const fn assert_send<T: Send>() {}
    const fn assert_sync<T: Sync>() {}

    #[test]
    fn async_gc_types_are_send_and_raw_val_matches_bex2_layout() {
        assert_send::<AsyncScope<'_>>();
        assert_send::<Root<'_, Str>>();
        assert_sync::<Root<'_, Str>>();
        assert_send::<Type<'_>>();
        assert_sync::<Type<'_>>();
        assert_send::<Thrown<'_>>();
        assert_eq!(size_of::<RawVal>(), 16);
        assert_eq!(align_of::<RawVal>(), 16);
    }

    #[test]
    fn direct_string_and_bytes_reads() {
        let smol = SmolStringObject::new_static("héllo🌍".as_bytes());
        let smol_val = Value::from_ptr(tag::SMOL_STRING, (&raw const smol).cast::<u8>());
        assert_eq!(__glue::borrow_str(smol_val), "héllo🌍");
        assert_eq!(__glue::str_char_len(smol_val), 6);
        assert_eq!(__glue::str_byte_len(smol_val), "héllo🌍".len());

        let shared = SharedStr::from("hello, 🌍 world from heap string!");
        let heap_str = StringObject::new(shared.clone());
        let heap_val = Value::from_ptr(tag::STRING, (&raw const heap_str).cast::<u8>());
        assert_eq!(
            __glue::borrow_str(heap_val),
            "hello, 🌍 world from heap string!"
        );
        assert_eq!(
            __glue::str_char_len(heap_val),
            "hello, 🌍 world from heap string!".chars().count()
        );
        assert_eq!(
            __glue::str_byte_len(heap_val),
            "hello, 🌍 world from heap string!".len()
        );

        let slice_obj = StringSliceObject::new(shared, 7, 4, 1);
        let slice_val = Value::from_ptr(tag::STRING_SLICE, (&raw const slice_obj).cast::<u8>());
        assert_eq!(__glue::borrow_str(slice_val), "🌍");
        assert_eq!(__glue::str_char_len(slice_val), 1);
        assert_eq!(__glue::str_byte_len(slice_val), 4);

        let bytes_obj = BytesObject::new(ThinArc::<[u8]>::from(&[1_u8, 2, 3, 255][..]));
        let bytes_val = Value::from_ptr(tag::BYTES, (&raw const bytes_obj).cast::<u8>());
        assert_eq!(__glue::borrow_bytes(bytes_val), &[1_u8, 2, 3, 255]);
    }

    #[test]
    fn direct_array_map_tuple_enum_instance_bigint_and_rust_class_reads() {
        // ArrayObject + ArrayStorageObject
        let st_layout = Layout::from_size_align(ArrayStorageObject::alloc_size(3), 16).unwrap();
        let st_raw = unsafe { alloc_zeroed(st_layout) };
        unsafe {
            let prefix = ptr::slice_from_raw_parts_mut(st_raw.cast::<TombstoneObject>(), 0)
                as *mut ArrayStorageObject;
            (&raw mut (*prefix).capacity).write(3);
            let data = ArrayStorageObject::data_ptr_raw(st_raw);
            (*data.add(0)).store_pub(Value::int(10));
            (*data.add(1)).store_pub(Value::int(20));
            (*data.add(2)).store_pub(Value::int(30));
        }
        let st_ptr = unsafe {
            ThinPtr::<ArrayStorageObject>::from_addr(NonNull::new_unchecked(st_raw.cast()))
        };
        let arr_obj = ArrayObject::new(None, 3, Some(st_ptr));
        let arr_val = Value::from_ptr(tag::ARRAY, (&raw const arr_obj).cast::<u8>());
        assert_eq!(__glue::array_len(arr_val), 3);
        assert_eq!(__glue::array_get(arr_val, 0), Some(Value::int(10)));
        assert_eq!(__glue::array_get(arr_val, 2), Some(Value::int(30)));
        assert_eq!(__glue::array_get(arr_val, 3), None);
        assert_eq!(
            Vec::<i64>::from_raw(ptr::null_mut(), arr_val),
            vec![10, 20, 30]
        );
        unsafe { dealloc(st_raw, st_layout) };

        // MapObject + MapEntriesObject (with a deleted tombstone in the middle)
        let cap = 3usize;
        let me_layout = Layout::from_size_align(MapEntriesObject::alloc_size(cap), 16).unwrap();
        let me_raw = unsafe { alloc_zeroed(me_layout) };
        unsafe {
            let prefix = ptr::slice_from_raw_parts_mut(me_raw.cast::<TombstoneObject>(), 0)
                as *mut MapEntriesObject;
            (&raw mut (*prefix).capacity).write(cap as u64);
            let recs = MapEntriesObject::records_ptr_raw(me_raw);
            let hashes = MapEntriesObject::hashes_ptr_raw(me_raw, cap);
            recs.add(0).write(MapRecord {
                key: SharedValue::new(Value::int(1)),
                value: SharedValue::new(Value::int(100)),
            });
            hashes.add(0).write(11);
            // Slot 1: deleted (hash == 0)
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
        let mut map_obj = MapObject::new(None, None, Some(me_ptr));
        map_obj.len = 2;
        map_obj.used = 3;
        let map_val = Value::from_ptr(tag::MAP, (&raw const map_obj).cast::<u8>());
        assert_eq!(__glue::map_len(map_val), 2);
        assert_eq!(
            __glue::map_entry(map_val, 0),
            Some((Value::int(1), Value::int(100)))
        );
        assert_eq!(
            __glue::map_entry(map_val, 1),
            Some((Value::int(2), Value::int(200)))
        );
        assert_eq!(__glue::map_entry(map_val, 2), None);
        assert_eq!(
            __glue::take_map::<i64, i64>(ptr::null_mut(), map_val),
            vec![(1, 100), (2, 200)]
        );
        unsafe { dealloc(me_raw, me_layout) };

        // TupleObject
        let tup_layout = Layout::from_size_align(TupleObject::alloc_size(2), 16).unwrap();
        let tup_raw = unsafe { alloc_zeroed(tup_layout) };
        unsafe {
            let prefix = ptr::slice_from_raw_parts_mut(tup_raw.cast::<TombstoneObject>(), 0)
                as *mut TupleObject;
            (&raw mut (*prefix).len).write(2);
            let slots = TupleObject::data_ptr_raw(tup_raw);
            let dummy_ty = ThinPtr::from_addr(NonNull::dangling());
            slots.add(0).write(TupleSlot {
                ty: dummy_ty,
                value: Value::int(7),
            });
            slots.add(1).write(TupleSlot {
                ty: dummy_ty,
                value: Value::bool(true),
            });
        }
        let tup_val = Value::from_ptr(tag::TUPLE, tup_raw);
        assert_eq!(__glue::tuple_len(tup_val), 2);
        assert_eq!(__glue::tuple_get_opt(tup_val, 0), Some(Value::int(7)));
        assert_eq!(__glue::tuple_get_opt(tup_val, 1), Some(Value::bool(true)));
        assert_eq!(__glue::tuple_get_opt(tup_val, 2), None);
        assert_eq!(<(i64, bool)>::from_raw(ptr::null_mut(), tup_val), (7, true));
        unsafe { dealloc(tup_raw, tup_layout) };

        // EnumVariantObject
        let dummy_enum = unsafe { ThinPtr::<EnumObject>::from_addr(NonNull::dangling()) };
        let ev = EnumVariantObject::new(
            2,
            TypeTag::from_raw(99),
            dummy_enum,
            SharedStr::from("Blue"),
            None,
            EnumVariantAttributes::default(),
        );
        let ev_val = Value::from_ptr(tag::ENUM_VARIANT, (&raw const ev).cast::<u8>());
        assert_eq!(__glue::enum_discriminant(ev_val), 2);

        // InstanceObject (1 type arg + 2 fields)
        let inst_layout = Layout::from_size_align(InstanceObject::alloc_size(3), 16).unwrap();
        let inst_raw = unsafe { alloc_zeroed(inst_layout) };
        unsafe {
            let prefix = ptr::slice_from_raw_parts_mut(inst_raw.cast::<TombstoneObject>(), 0)
                as *mut InstanceObject;
            (&raw mut (*prefix).type_args).write(1);
            (&raw mut (*prefix).fields).write(2);
            let slots = InstanceObject::slots_ptr_raw(inst_raw);
            (*slots.add(0)).store_pub(Value::NULL); // type arg 0
            (*slots.add(1)).store_pub(Value::int(41)); // field 0
            (*slots.add(2)).store_pub(Value::int(99)); // field 1
        }
        let inst_val = Value::from_ptr(tag::INSTANCE, inst_raw);
        assert_eq!(__glue::instance_get_field(inst_val, 0), Value::int(41));
        assert_eq!(__glue::instance_get_field(inst_val, 1), Value::int(99));
        assert_eq!(__glue::instance_get_field(inst_val, 2), Value::NULL);
        __glue::instance_set_field(inst_val, 0, Value::int(42));
        assert_eq!(__glue::instance_get_field(inst_val, 0), Value::int(42));
        unsafe { dealloc(inst_raw, inst_layout) };

        // BigIntObject (two's-complement LE limbs)
        let bi_layout = Layout::from_size_align(BigIntObject::alloc_size(2), 16).unwrap();
        let bi_raw = unsafe { alloc_zeroed(bi_layout) };
        unsafe {
            let prefix = ptr::slice_from_raw_parts_mut(bi_raw.cast::<TombstoneObject>(), 0)
                as *mut BigIntObject;
            (&raw mut (*prefix).limb_count).write(2);
            let limbs = BigIntObject::limbs_ptr_raw(bi_raw);
            limbs.add(0).write(0x0807_0605_0403_0201);
            limbs.add(1).write(0x0000_0000_0000_0009);
        }
        let bi_val = Value::from_ptr(tag::BIGINT, bi_raw);
        let decoded = BigInt::from_raw(ptr::null_mut(), bi_val);
        assert_eq!(
            decoded.0,
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0, 0, 0, 0, 0, 0]
        );
        unsafe { dealloc(bi_raw, bi_layout) };

        // RustInstanceObject
        let ri_layout = Layout::from_size_align(RustInstanceObject::alloc_size(0), 16).unwrap();
        let ri_raw = unsafe { alloc_zeroed(ri_layout) };
        let erased: Arc<dyn StdAny + Send + Sync> = Arc::new(1234_i64);
        let boxed = Box::into_raw(Box::new(erased)).cast::<c_void>();
        unsafe {
            let prefix = ptr::slice_from_raw_parts_mut(ri_raw.cast::<TombstoneObject>(), 0)
                as *mut RustInstanceObject;
            // Write header via raw pointer (header field is pub(crate), ObjectHeader is 2 bytes at offset 0).
            ri_raw
                .cast::<ObjectHeader>()
                .write(ObjectHeader::new(ObjectLayout::RustInstance));
            (&raw mut (*prefix).type_args).write(0);
            (&raw mut (*prefix).payload).write(RustInstanceData {
                data: boxed,
                drop_fn: None,
            });
        }
        let ri_val = Value::from_ptr(tag::RUST_INSTANCE, ri_raw);
        assert_eq!(*__glue::borrow_rust_class::<i64>(ri_val), 1234);
        assert_eq!(*__glue::share_rust_class::<i64>(ri_val), 1234);
        unsafe {
            drop(Box::from_raw(boxed.cast::<Arc<dyn StdAny + Send + Sync>>()));
            dealloc(ri_raw, ri_layout);
        }
    }
}

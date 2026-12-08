//! BEP-092 Rust native runtime API types and C-ABI glue helpers.
//!
//! Layered directly on [`bex2_heap_types`]: heap object reads and field writes
//! operate directly on `bex2_heap_types` objects with zero FFI overhead, while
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
    cell::Cell,
    convert::Infallible,
    ffi::c_void,
    future::Future,
    marker::PhantomData,
    pin::Pin,
    ptr,
    sync::Arc,
    task::{Context, Poll},
};

pub use baml_type;
pub use bex2_heap_types as heap;
#[cfg(feature = "tokio")]
pub use bex2_tokio_compat::{TokioBridge, TokioTask, tokio_spawn, tokio_spawn_blocking};

thread_local! {
    /// Active worker context while polling a native async future on this OS thread.
    ///
    /// Allows `AsyncScope` to stay sound across multi-worker work stealing: each
    /// poll binds the *current* polling worker rather than the worker that started
    /// the future.
    static CURRENT_POLL_CTX: Cell<*mut BamlCtx> = const { Cell::new(ptr::null_mut()) };

    /// Root-stack mark captured by `enter_async_scope` right before `root_async`
    /// pushes the async function's arguments, consumed by `spawn_gc_async`.
    static ASYNC_ENTRY_MARK: Cell<Option<usize>> = const { Cell::new(None) };
}

struct PollCtxGuard(*mut BamlCtx);

impl PollCtxGuard {
    #[inline]
    fn enter(ctx: *mut BamlCtx) -> Self {
        let prev = CURRENT_POLL_CTX.with(|cell| cell.replace(ctx));
        Self(prev)
    }
}

impl Drop for PollCtxGuard {
    #[inline]
    fn drop(&mut self) {
        CURRENT_POLL_CTX.with(|cell| cell.set(self.0));
    }
}

/// 16-byte C-ABI value slot (`bex2_heap_types::Value`).
pub type RawVal = bex2_heap_types::Value;

/// Opaque runtime/worker context pointer passed across the BEP-092 C ABI (`*mut OSWorker`).
#[repr(C)]
pub struct BamlCtx {
    _private: [u8; 0],
}

/// Statically binds a Rust struct to its generated BAML `rust class` marker type.
///
/// Implemented in the owning crate so any crate importing the Rust type gets
/// zero-cost, safe typed access via [`GcScope::rust_ref`] / [`GcScope::rust_arc`].
pub trait RustClassBacking: Send + Sync + 'static {
    type Marker: ?Sized;
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Scope<'_> {}
    impl Sealed for super::AsyncScope<'_> {}
}

/// Unified GC scope interface implemented by both [`Scope<'s>`] and [`AsyncScope<'s>`].
///
/// Enables generated builders (`Class::alloc`, `RustClass::instance`, `state`, `share`)
/// and user helpers to operate uniformly over sync and async GC scopes.
pub trait GcScope<'s>: sealed::Sealed {
    #[doc(hidden)]
    fn __ctx_ptr(&self) -> *mut BamlCtx;

    /// Reads the raw [`bex2_heap_types::Value`] currently stored in a rooted handle.
    #[inline]
    fn raw_value<M: ?Sized>(&self, root: &Root<'s, M>) -> bex2_heap_types::Value {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(self.__ctx_ptr(), root.slot(), &raw mut out) };
        out
    }

    /// Pushes a raw [`bex2_heap_types::Value`] onto this scope's GC root stack.
    #[inline]
    fn root_value(&mut self, val: bex2_heap_types::Value) -> Root<'s, Any> {
        self.root_as(val)
    }

    /// Pushes a raw [`bex2_heap_types::Value`] onto this scope's GC root stack with marker `M`.
    #[inline]
    fn root_as<M: ?Sized>(&mut self, val: bex2_heap_types::Value) -> Root<'s, M> {
        let slot = unsafe { ffi::baml_native_rt_push_root(self.__ctx_ptr(), &raw const val) };
        Root::from_slot(slot)
    }

    /// Borrows a rooted BAML `string` as `&str` with zero FFI overhead.
    #[inline]
    fn str_as_str<'a>(&'a self, root: &Root<'s, Str>) -> &'a str {
        __glue::borrow_str(self.raw_value(root))
    }

    /// Allocates a BAML `string` from `s` and roots it in this scope.
    #[inline]
    fn alloc_str(&mut self, s: &str) -> Root<'s, Str> {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_string(self.__ctx_ptr(), s.as_ptr(), s.len(), &raw mut out);
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.__ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Borrows a rooted BAML `uint8array` as `&[u8]` with zero FFI overhead.
    #[inline]
    fn bytes_as_slice<'a>(&'a self, root: &Root<'s, Bytes>) -> &'a [u8] {
        __glue::borrow_bytes(self.raw_value(root))
    }

    /// Allocates a BAML `uint8array` from `bytes` and roots it in this scope.
    #[inline]
    fn alloc_bytes(&mut self, bytes: &[u8]) -> Root<'s, Bytes> {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_bytes(
                self.__ctx_ptr(),
                bytes.as_ptr(),
                bytes.len(),
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.__ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Allocates a BAML `bigint` from little-endian two's-complement bytes and roots it.
    #[inline]
    fn alloc_bigint(&mut self, signed_le_bytes: &[u8]) -> Root<'s, Bigint> {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_bigint(
                self.__ctx_ptr(),
                signed_le_bytes.as_ptr(),
                signed_le_bytes.len(),
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.__ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Allocates a BAML array initialized with `elems` and roots it in this scope.
    #[inline]
    fn alloc_array<M: ?Sized>(&mut self, elems: &[bex2_heap_types::Value]) -> Root<'s, Array<M>> {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_array(
                self.__ctx_ptr(),
                elems.as_ptr(),
                elems.len(),
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.__ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Allocates a BAML map from parallel `(keys, vals)` slices and roots it.
    #[inline]
    fn alloc_map<K: ?Sized, V: ?Sized>(
        &mut self,
        keys: &[bex2_heap_types::Value],
        vals: &[bex2_heap_types::Value],
    ) -> Root<'s, Map<K, V>> {
        let len = keys.len().min(vals.len());
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_map(
                self.__ctx_ptr(),
                keys.as_ptr(),
                vals.as_ptr(),
                len,
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.__ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Allocates a BAML tuple from `elems` and roots it.
    #[inline]
    fn alloc_tuple(&mut self, elems: &[bex2_heap_types::Value]) -> Root<'s, Any> {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_tuple(
                self.__ctx_ptr(),
                elems.as_ptr(),
                elems.len(),
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.__ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Allocates a BAML class instance for a runtime [`bex2_heap_types::ClassObject`]
    /// descriptor and roots it in this scope.
    #[inline]
    fn alloc_instance_with_class(
        &mut self,
        class: bex2_heap_types::ThinPtr<bex2_heap_types::ClassObject>,
        fields: &[bex2_heap_types::Value],
    ) -> Root<'s, Any> {
        let raw = __glue::alloc_instance_by_class(
            self.__ctx_ptr(),
            class.addr().as_ptr().cast::<u8>(),
            fields,
        );
        self.root_value(raw)
    }

    /// Converts an owned Rust value (`T: ToRawVal`) into a raw [`bex2_heap_types::Value`].
    #[inline]
    fn to_raw<T: ToRawVal>(&mut self, val: T) -> bex2_heap_types::Value {
        val.to_raw(self.__ctx_ptr())
    }

    /// Converts an owned Rust value (`T: ToRawVal`) and roots it as `Root<'s, M>`.
    #[inline]
    fn root_owned<M: ?Sized, T: ToRawVal>(&mut self, val: T) -> Root<'s, M> {
        let raw = val.to_raw(self.__ctx_ptr());
        let slot = unsafe { ffi::baml_native_rt_push_root(self.__ctx_ptr(), &raw const raw) };
        Root::from_slot(slot)
    }

    /// Decodes an owned Rust value (`T: FromRawVal`) from a raw [`bex2_heap_types::Value`].
    #[inline]
    #[allow(clippy::wrong_self_convention)]
    fn from_raw_owned<T: FromRawVal>(&self, val: bex2_heap_types::Value) -> T {
        T::from_raw(self.__ctx_ptr(), val)
    }

    /// Returns the [`bex2_heap_types::ObjectLayout`] of a heap-object `Value`, or `None` for immediates.
    #[inline]
    fn value_layout(&self, val: bex2_heap_types::Value) -> Option<bex2_heap_types::ObjectLayout> {
        __glue::value_layout_pub(val)
    }

    /// Borrows a raw BAML `string` value as `&str` with zero FFI overhead.
    #[inline]
    fn raw_str(&self, val: bex2_heap_types::Value) -> &str {
        __glue::borrow_str(val)
    }

    /// Borrows a raw BAML `uint8array` value as `&[u8]` with zero FFI overhead.
    #[inline]
    fn raw_bytes(&self, val: bex2_heap_types::Value) -> &[u8] {
        __glue::borrow_bytes(val)
    }

    /// Reads a raw BAML `bigint` (or `int`) value as little-endian two's-complement bytes.
    #[inline]
    fn raw_bigint_le_bytes(&self, val: bex2_heap_types::Value) -> Vec<u8> {
        __glue::read_bigint_le_bytes(val)
    }

    /// Returns the length of a raw BAML array value.
    #[inline]
    fn raw_array_len(&self, val: bex2_heap_types::Value) -> usize {
        __glue::array_len(val)
    }

    /// Reads element `idx` of a raw BAML array value.
    #[inline]
    fn raw_array_get(
        &self,
        val: bex2_heap_types::Value,
        idx: usize,
    ) -> Option<bex2_heap_types::Value> {
        __glue::array_get(val, idx)
    }

    /// Returns the number of live entries of a raw BAML map value.
    #[inline]
    fn raw_map_len(&self, val: bex2_heap_types::Value) -> usize {
        __glue::map_len(val)
    }

    /// Reads the `idx`-th live `(key, value)` entry of a raw BAML map value.
    #[inline]
    fn raw_map_entry(
        &self,
        val: bex2_heap_types::Value,
        idx: usize,
    ) -> Option<(bex2_heap_types::Value, bex2_heap_types::Value)> {
        __glue::map_entry(val, idx)
    }

    /// Returns the length of a raw BAML tuple value.
    #[inline]
    fn raw_tuple_len(&self, val: bex2_heap_types::Value) -> usize {
        __glue::tuple_len(val)
    }

    /// Reads element `idx` of a raw BAML tuple value.
    #[inline]
    fn raw_tuple_get(
        &self,
        val: bex2_heap_types::Value,
        idx: usize,
    ) -> Option<bex2_heap_types::Value> {
        __glue::tuple_get_opt(val, idx)
    }

    /// Reads field `field_idx` of a raw BAML class instance.
    #[inline]
    fn raw_instance_get_field(
        &self,
        val: bex2_heap_types::Value,
        field_idx: usize,
    ) -> bex2_heap_types::Value {
        __glue::instance_get_field(val, field_idx)
    }

    /// Reads the 0-based discriminant of a raw BAML enum variant.
    #[inline]
    fn raw_enum_discriminant(&self, val: bex2_heap_types::Value) -> i64 {
        __glue::enum_discriminant(val)
    }

    /// Borrows the Rust backing state of a rooted `rust class` handle with zero FFI overhead.
    #[inline]
    fn rust_ref<'a, T: RustClassBacking>(&'a self, root: &Root<'s, T::Marker>) -> &'a T {
        __glue::borrow_rust_class::<T>(self.raw_value(root))
    }

    /// Clones an `Arc<T>` handle to the Rust backing state of a rooted `rust class`.
    #[inline]
    fn rust_arc<T: RustClassBacking>(&self, root: &Root<'s, T::Marker>) -> Arc<T> {
        __glue::share_rust_class::<T>(self.raw_value(root))
    }
}

impl<'s> GcScope<'s> for Scope<'s> {
    #[inline]
    fn __ctx_ptr(&self) -> *mut BamlCtx {
        self.ctx_ptr()
    }
}

impl<'s> GcScope<'s> for AsyncScope<'s> {
    #[inline]
    fn __ctx_ptr(&self) -> *mut BamlCtx {
        self.ctx_ptr()
    }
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

    /// Reads the raw [`bex2_heap_types::Value`] currently stored in a rooted handle.
    #[inline]
    pub fn raw_value<M: ?Sized>(&self, root: &Root<'s, M>) -> bex2_heap_types::Value {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(self.ctx_ptr(), root.slot(), &raw mut out) };
        out
    }

    /// Pushes a raw [`bex2_heap_types::Value`] onto this scope's GC root stack.
    #[inline]
    pub fn root_value(&mut self, val: bex2_heap_types::Value) -> Root<'s, Any> {
        self.root_as(val)
    }

    /// Pushes a raw [`bex2_heap_types::Value`] onto this scope's GC root stack with marker `M`.
    #[inline]
    pub fn root_as<M: ?Sized>(&mut self, val: bex2_heap_types::Value) -> Root<'s, M> {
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
    ) -> Option<bex2_heap_types::Value> {
        __glue::array_get(self.raw_value(root), idx)
    }

    /// Allocates a BAML array initialized with `elems` and roots it in this scope.
    #[inline]
    pub fn alloc_array<M: ?Sized>(
        &mut self,
        elems: &[bex2_heap_types::Value],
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
    ) -> Option<(bex2_heap_types::Value, bex2_heap_types::Value)> {
        __glue::map_entry(self.raw_value(root), idx)
    }

    /// Reads field `field_idx` from a rooted BAML class instance with zero FFI overhead.
    #[inline]
    pub fn instance_get_field<M: ?Sized>(
        &self,
        root: &Root<'s, M>,
        field_idx: usize,
    ) -> bex2_heap_types::Value {
        __glue::instance_get_field(self.raw_value(root), field_idx)
    }

    /// Stores `val` into field `field_idx` of a rooted BAML class instance with zero FFI overhead.
    #[inline]
    pub fn instance_set_field<M: ?Sized>(
        &self,
        root: &Root<'s, M>,
        field_idx: usize,
        val: bex2_heap_types::Value,
    ) {
        __glue::instance_set_field(self.__ctx_ptr(), self.raw_value(root), field_idx, val);
    }

    /// Returns the number of elements in a rooted BAML tuple with zero FFI overhead.
    #[inline]
    pub fn tuple_len(&self, root: &Root<'s, Any>) -> usize {
        __glue::tuple_len(self.raw_value(root))
    }

    /// Reads element `idx` from a rooted BAML tuple with zero FFI overhead.
    #[inline]
    pub fn tuple_get(&self, root: &Root<'s, Any>, idx: usize) -> Option<bex2_heap_types::Value> {
        __glue::tuple_get_opt(self.raw_value(root), idx)
    }

    /// Reads a rooted BAML `bigint` as little-endian two's-complement bytes.
    #[inline]
    pub fn bigint_le_bytes(&self, root: &Root<'s, Bigint>) -> Vec<u8> {
        __glue::read_bigint_le_bytes(self.raw_value(root))
    }

    /// Allocates a BAML `bigint` from little-endian two's-complement bytes and roots it.
    #[inline]
    pub fn alloc_bigint(&mut self, signed_le_bytes: &[u8]) -> Root<'s, Bigint> {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_bigint(
                self.ctx_ptr(),
                signed_le_bytes.as_ptr(),
                signed_le_bytes.len(),
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Allocates a BAML map from parallel `(keys, vals)` slices and roots it.
    #[inline]
    pub fn alloc_map<K: ?Sized, V: ?Sized>(
        &mut self,
        keys: &[bex2_heap_types::Value],
        vals: &[bex2_heap_types::Value],
    ) -> Root<'s, Map<K, V>> {
        let len = keys.len().min(vals.len());
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_map(
                self.ctx_ptr(),
                keys.as_ptr(),
                vals.as_ptr(),
                len,
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Allocates a BAML tuple from `elems` and roots it.
    #[inline]
    pub fn alloc_tuple(&mut self, elems: &[bex2_heap_types::Value]) -> Root<'s, Any> {
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_tuple(
                self.ctx_ptr(),
                elems.as_ptr(),
                elems.len(),
                &raw mut out,
            );
        }
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx_ptr(), &raw const out) };
        Root::from_slot(slot)
    }

    /// Converts an owned Rust value (`T: ToRawVal`) into a raw [`bex2_heap_types::Value`].
    #[inline]
    pub fn to_raw<T: ToRawVal>(&mut self, val: T) -> bex2_heap_types::Value {
        val.to_raw(self.ctx_ptr())
    }

    /// Converts an owned Rust value (`T: ToRawVal`) and roots it as `Root<'s, M>`.
    #[inline]
    pub fn root_owned<M: ?Sized, T: ToRawVal>(&mut self, val: T) -> Root<'s, M> {
        let raw = val.to_raw(self.ctx_ptr());
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx_ptr(), &raw const raw) };
        Root::from_slot(slot)
    }

    /// Decodes an owned Rust value (`T: FromRawVal`) from a raw [`bex2_heap_types::Value`].
    #[inline]
    pub fn from_raw_owned<T: FromRawVal>(&self, val: bex2_heap_types::Value) -> T {
        T::from_raw(self.ctx_ptr(), val)
    }

    /// Returns the [`bex2_heap_types::ObjectLayout`] of a heap-object `Value`, or `None` for immediates.
    #[inline]
    pub fn value_layout(
        &self,
        val: bex2_heap_types::Value,
    ) -> Option<bex2_heap_types::ObjectLayout> {
        __glue::value_layout_pub(val)
    }

    /// Borrows a raw BAML `string` value as `&str` with zero FFI overhead.
    #[inline]
    pub fn raw_str(&self, val: bex2_heap_types::Value) -> &str {
        __glue::borrow_str(val)
    }

    /// Borrows a raw BAML `uint8array` value as `&[u8]` with zero FFI overhead.
    #[inline]
    pub fn raw_bytes(&self, val: bex2_heap_types::Value) -> &[u8] {
        __glue::borrow_bytes(val)
    }

    /// Reads a raw BAML `bigint` (or `int`) value as little-endian two's-complement bytes.
    #[inline]
    pub fn raw_bigint_le_bytes(&self, val: bex2_heap_types::Value) -> Vec<u8> {
        __glue::read_bigint_le_bytes(val)
    }

    /// Returns the length of a raw BAML array value.
    #[inline]
    pub fn raw_array_len(&self, val: bex2_heap_types::Value) -> usize {
        __glue::array_len(val)
    }

    /// Reads element `idx` of a raw BAML array value.
    #[inline]
    pub fn raw_array_get(
        &self,
        val: bex2_heap_types::Value,
        idx: usize,
    ) -> Option<bex2_heap_types::Value> {
        __glue::array_get(val, idx)
    }

    /// Returns the number of live entries of a raw BAML map value.
    #[inline]
    pub fn raw_map_len(&self, val: bex2_heap_types::Value) -> usize {
        __glue::map_len(val)
    }

    /// Reads the `idx`-th live `(key, value)` entry of a raw BAML map value.
    #[inline]
    pub fn raw_map_entry(
        &self,
        val: bex2_heap_types::Value,
        idx: usize,
    ) -> Option<(bex2_heap_types::Value, bex2_heap_types::Value)> {
        __glue::map_entry(val, idx)
    }

    /// Returns the length of a raw BAML tuple value.
    #[inline]
    pub fn raw_tuple_len(&self, val: bex2_heap_types::Value) -> usize {
        __glue::tuple_len(val)
    }

    /// Reads element `idx` of a raw BAML tuple value.
    #[inline]
    pub fn raw_tuple_get(
        &self,
        val: bex2_heap_types::Value,
        idx: usize,
    ) -> Option<bex2_heap_types::Value> {
        __glue::tuple_get_opt(val, idx)
    }

    /// Reads field `field_idx` of a raw BAML class instance.
    #[inline]
    pub fn raw_instance_get_field(
        &self,
        val: bex2_heap_types::Value,
        field_idx: usize,
    ) -> bex2_heap_types::Value {
        __glue::instance_get_field(val, field_idx)
    }

    /// Reads the 0-based discriminant of a raw BAML enum variant.
    #[inline]
    pub fn raw_enum_discriminant(&self, val: bex2_heap_types::Value) -> i64 {
        __glue::enum_discriminant(val)
    }

    /// Allocates a BAML class instance for a runtime [`bex2_heap_types::ClassObject`]
    /// descriptor and roots it in this scope.
    #[inline]
    pub fn alloc_instance_with_class(
        &mut self,
        class: bex2_heap_types::ThinPtr<bex2_heap_types::ClassObject>,
        fields: &[bex2_heap_types::Value],
    ) -> Root<'s, Any> {
        let raw = __glue::alloc_instance_by_class(
            self.ctx_ptr(),
            class.addr().as_ptr().cast::<u8>(),
            fields,
        );
        self.root_value(raw)
    }

    /// Borrows the Rust backing state of a rooted `rust class` handle with zero FFI overhead.
    #[inline]
    pub fn rust_ref<'a, T: RustClassBacking>(&'a self, root: &Root<'s, T::Marker>) -> &'a T {
        __glue::borrow_rust_class::<T>(self.raw_value(root))
    }

    /// Clones an `Arc<T>` handle to the Rust backing state of a rooted `rust class`.
    #[inline]
    pub fn rust_arc<T: RustClassBacking>(&self, root: &Root<'s, T::Marker>) -> Arc<T> {
        __glue::share_rust_class::<T>(self.raw_value(root))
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

impl<'s> AsyncScope<'s> {
    #[inline]
    pub(crate) fn ctx_ptr(&self) -> *mut BamlCtx {
        let current = CURRENT_POLL_CTX.with(Cell::get);
        if !current.is_null() {
            current
        } else {
            self.ctx as *mut BamlCtx
        }
    }

    /// Reads the raw [`bex2_heap_types::Value`] currently stored in a rooted handle.
    #[inline]
    pub fn raw_value<M: ?Sized>(&self, root: &Root<'s, M>) -> bex2_heap_types::Value {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_get_root(self.ctx_ptr(), root.slot(), &raw mut out) };
        out
    }

    /// Pushes a raw [`bex2_heap_types::Value`] onto this scope's GC root stack.
    #[inline]
    pub fn root_value(&mut self, val: bex2_heap_types::Value) -> Root<'s, Any> {
        self.root_as(val)
    }

    /// Pushes a raw [`bex2_heap_types::Value`] onto this scope's GC root stack with marker `M`.
    #[inline]
    pub fn root_as<M: ?Sized>(&mut self, val: bex2_heap_types::Value) -> Root<'s, M> {
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx_ptr(), &raw const val) };
        Root::from_slot(slot)
    }

    /// Borrows a rooted BAML `string` as `&str` with zero FFI overhead.
    #[inline]
    pub fn str_as_str<'a>(&'a self, root: &Root<'s, Str>) -> &'a str {
        __glue::borrow_str(self.raw_value(root))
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
        __glue::borrow_bytes(self.raw_value(root))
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

    /// Converts an owned Rust value (`T: ToRawVal`) and roots it as `Root<'s, M>`.
    #[inline]
    pub fn root_owned<M: ?Sized, T: ToRawVal>(&mut self, val: T) -> Root<'s, M> {
        let raw = val.to_raw(self.ctx_ptr());
        let slot = unsafe { ffi::baml_native_rt_push_root(self.ctx_ptr(), &raw const raw) };
        Root::from_slot(slot)
    }

    /// Decodes an owned Rust value (`T: FromRawVal`) from a raw [`bex2_heap_types::Value`].
    #[inline]
    pub fn from_raw_owned<T: FromRawVal>(&self, val: bex2_heap_types::Value) -> T {
        T::from_raw(self.ctx_ptr(), val)
    }

    /// Allocates a BAML `bigint` from little-endian two's-complement bytes and roots it.
    #[inline]
    pub fn alloc_bigint(&mut self, signed_le_bytes: &[u8]) -> Root<'s, Bigint> {
        GcScope::alloc_bigint(self, signed_le_bytes)
    }

    /// Allocates a BAML array initialized with `elems` and roots it in this scope.
    #[inline]
    pub fn alloc_array<M: ?Sized>(
        &mut self,
        elems: &[bex2_heap_types::Value],
    ) -> Root<'s, Array<M>> {
        GcScope::alloc_array(self, elems)
    }

    /// Allocates a BAML map from parallel `(keys, vals)` slices and roots it.
    #[inline]
    pub fn alloc_map<K: ?Sized, V: ?Sized>(
        &mut self,
        keys: &[bex2_heap_types::Value],
        vals: &[bex2_heap_types::Value],
    ) -> Root<'s, Map<K, V>> {
        GcScope::alloc_map(self, keys, vals)
    }

    /// Allocates a BAML tuple from `elems` and roots it.
    #[inline]
    pub fn alloc_tuple(&mut self, elems: &[bex2_heap_types::Value]) -> Root<'s, Any> {
        GcScope::alloc_tuple(self, elems)
    }

    /// Allocates a BAML class instance for a runtime [`bex2_heap_types::ClassObject`]
    /// descriptor and roots it in this scope.
    #[inline]
    pub fn alloc_instance_with_class(
        &mut self,
        class: bex2_heap_types::ThinPtr<bex2_heap_types::ClassObject>,
        fields: &[bex2_heap_types::Value],
    ) -> Root<'s, Any> {
        GcScope::alloc_instance_with_class(self, class, fields)
    }

    /// Converts an owned Rust value (`T: ToRawVal`) into a raw [`bex2_heap_types::Value`].
    #[inline]
    pub fn to_raw<T: ToRawVal>(&mut self, val: T) -> bex2_heap_types::Value {
        GcScope::to_raw(self, val)
    }

    /// Returns the [`bex2_heap_types::ObjectLayout`] of a heap-object `Value`, or `None` for immediates.
    #[inline]
    pub fn value_layout(
        &self,
        val: bex2_heap_types::Value,
    ) -> Option<bex2_heap_types::ObjectLayout> {
        __glue::value_layout_pub(val)
    }

    /// Borrows a raw BAML `string` value as `&str` with zero FFI overhead.
    #[inline]
    pub fn raw_str(&self, val: bex2_heap_types::Value) -> &str {
        __glue::borrow_str(val)
    }

    /// Borrows a raw BAML `uint8array` value as `&[u8]` with zero FFI overhead.
    #[inline]
    pub fn raw_bytes(&self, val: bex2_heap_types::Value) -> &[u8] {
        __glue::borrow_bytes(val)
    }

    /// Reads a raw BAML `bigint` (or `int`) value as little-endian two's-complement bytes.
    #[inline]
    pub fn raw_bigint_le_bytes(&self, val: bex2_heap_types::Value) -> Vec<u8> {
        __glue::read_bigint_le_bytes(val)
    }

    /// Returns the length of a raw BAML array value.
    #[inline]
    pub fn raw_array_len(&self, val: bex2_heap_types::Value) -> usize {
        __glue::array_len(val)
    }

    /// Reads element `idx` of a raw BAML array value.
    #[inline]
    pub fn raw_array_get(
        &self,
        val: bex2_heap_types::Value,
        idx: usize,
    ) -> Option<bex2_heap_types::Value> {
        __glue::array_get(val, idx)
    }

    /// Returns the number of live entries of a raw BAML map value.
    #[inline]
    pub fn raw_map_len(&self, val: bex2_heap_types::Value) -> usize {
        __glue::map_len(val)
    }

    /// Reads the `idx`-th live `(key, value)` entry of a raw BAML map value.
    #[inline]
    pub fn raw_map_entry(
        &self,
        val: bex2_heap_types::Value,
        idx: usize,
    ) -> Option<(bex2_heap_types::Value, bex2_heap_types::Value)> {
        __glue::map_entry(val, idx)
    }

    /// Returns the length of a raw BAML tuple value.
    #[inline]
    pub fn raw_tuple_len(&self, val: bex2_heap_types::Value) -> usize {
        __glue::tuple_len(val)
    }

    /// Reads element `idx` of a raw BAML tuple value.
    #[inline]
    pub fn raw_tuple_get(
        &self,
        val: bex2_heap_types::Value,
        idx: usize,
    ) -> Option<bex2_heap_types::Value> {
        __glue::tuple_get_opt(val, idx)
    }

    /// Reads field `field_idx` of a raw BAML class instance.
    #[inline]
    pub fn raw_instance_get_field(
        &self,
        val: bex2_heap_types::Value,
        field_idx: usize,
    ) -> bex2_heap_types::Value {
        __glue::instance_get_field(val, field_idx)
    }

    /// Reads the 0-based discriminant of a raw BAML enum variant.
    #[inline]
    pub fn raw_enum_discriminant(&self, val: bex2_heap_types::Value) -> i64 {
        __glue::enum_discriminant(val)
    }

    /// Reads the number of live entries in a rooted BAML map with zero FFI overhead.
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
    ) -> Option<(bex2_heap_types::Value, bex2_heap_types::Value)> {
        __glue::map_entry(self.raw_value(root), idx)
    }

    /// Reads field `field_idx` from a rooted BAML class instance with zero FFI overhead.
    #[inline]
    pub fn instance_get_field<M: ?Sized>(
        &self,
        root: &Root<'s, M>,
        field_idx: usize,
    ) -> bex2_heap_types::Value {
        __glue::instance_get_field(self.raw_value(root), field_idx)
    }

    /// Borrows the Rust backing state of a rooted `rust class` handle with zero FFI overhead.
    #[inline]
    pub fn rust_ref<'a, T: RustClassBacking>(&'a self, root: &Root<'s, T::Marker>) -> &'a T {
        __glue::borrow_rust_class::<T>(self.raw_value(root))
    }

    /// Clones an `Arc<T>` handle to the Rust backing state of a rooted `rust class`.
    #[inline]
    pub fn rust_arc<T: RustClassBacking>(&self, root: &Root<'s, T::Marker>) -> Arc<T> {
        __glue::share_rust_class::<T>(self.raw_value(root))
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

/// Returns the process CLI `argv` snapshot configured by the BAML runtime
/// (falling back to `std::env::args()` when no override is installed).
pub fn runtime_argv() -> Vec<String> {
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
        ffi::baml_native_rt_argv_visit((&raw mut out).cast::<c_void>(), push_arg);
    }
    out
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

impl Type<'_> {
    /// Returns the raw [`bex2_heap_types::Value`] backing this runtime type handle.
    #[inline]
    pub const fn raw(self) -> bex2_heap_types::Value {
        self.raw
    }

    /// Borrows the underlying static [`bex2_heap_types::TypeObject`], if present.
    #[inline]
    pub fn as_type_object(&self) -> Option<&bex2_heap_types::TypeObject> {
        __glue::borrow_type_object(self.raw)
    }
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

/// Sealed marker trait for the [`BamlCtx`] pointer parameter of [`ToRawVal`]
/// and [`IntoThrownRawVal`].
///
/// Generated `common_bindings` crates implement `ToRawVal<C>` and
/// `IntoThrownRawVal<C>` generically over `C: __BamlCtxMarker` so `rustc`
/// monomorphizes each type's linker symbol reference (`__baml_class_*` /
/// `__baml_enum_*`) only in downstream crates that actually construct that type.
#[doc(hidden)]
pub trait __BamlCtxMarker {
    fn as_baml_ctx_ptr(ptr: *mut Self) -> *mut BamlCtx;
}

impl __BamlCtxMarker for BamlCtx {
    #[inline]
    fn as_baml_ctx_ptr(ptr: *mut Self) -> *mut BamlCtx {
        ptr
    }
}

/// Extracts an owned or scalar Rust value from a BAML [`RawVal`].
pub trait FromRawVal: Sized {
    fn from_raw(ctx: *mut BamlCtx, raw: RawVal) -> Self;
}

/// Converts a Rust value (owned, scalar, or rooted handle) into a BAML [`RawVal`].
pub trait ToRawVal<C: __BamlCtxMarker = BamlCtx> {
    fn to_raw(self, ctx: *mut C) -> RawVal;
}

/// Converts a Rust error or panic value into `(RawVal, is_panic)` for BAML unwinding.
pub trait IntoThrownRawVal<C: __BamlCtxMarker = BamlCtx> {
    fn into_thrown_raw(self, ctx: *mut C) -> (RawVal, bool);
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
        raw.as_boolean().unwrap_or(false)
    }
}
impl ToRawVal for bool {
    #[inline]
    fn to_raw(self, _ctx: *mut BamlCtx) -> RawVal {
        RawVal::boolean(self)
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
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_bigint(ctx, self.0.as_ptr(), self.0.len(), &raw mut out);
        }
        out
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

#[allow(improper_ctypes)]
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
        pub(crate) fn baml_native_rt_alloc_bigint(
            ctx: *mut BamlCtx,
            le_bytes_ptr: *const u8,
            le_bytes_len: usize,
            out: *mut RawVal,
        );
        pub(crate) fn baml_native_rt_argv_visit(
            user_data: *mut c_void,
            push_fn: unsafe extern "C" fn(*mut c_void, *const u8, usize),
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
        pub(crate) fn baml_native_rt_set_async_fast_result(
            ctx: *mut BamlCtx,
            val: *const RawVal,
        ) -> *mut c_void;
        pub(crate) fn baml_native_rt_task_is_cancelled(ctx: *mut BamlCtx) -> u8;
    }
}

// ── Hidden glue helpers called by generated `baml_glue_<pkg>_<crate>` & bindings ─

#[doc(hidden)]
#[allow(clippy::cast_ptr_alignment)]
pub mod __glue {
    use std::{
        mem::size_of,
        ptr::{self, NonNull},
        sync::atomic::{AtomicU32, Ordering, fence},
    };

    use bex2_heap_types::{
        ArrayObject, ArrayStorageObject, BigIntObject, BytesObject, EnumObject, EnumVariantObject,
        InstanceObject, MapEntriesObject, MapObject, MapRecord, Object, ObjectHeader, ObjectLayout,
        RustInstanceObject, SharedValue, SmolStringObject, StringObject, StringSliceObject,
        TAG_TRUNC_ENUM, ThinPtr, TombstoneObject, TruncatedTypeTag, TupleObject, TupleSlot,
        atomic_load_u128_relaxed,
    };

    use super::{
        ASYNC_ENTRY_MARK, Arc, AsyncScope, BamlCtx, Cell, Context, FromRawVal, Future,
        IntoThrownRawVal, PhantomData, Pin, Poll, PollCtxGuard, RawVal, Root, Scope, StdAny,
        ToRawVal, Type, c_void, ffi,
    };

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

    pub(crate) const ARRAY_STORAGE_DATA_OFFSET: usize = ArrayStorageObject::DATA_OFFSET;
    pub(crate) const MAP_ENTRIES_RECORDS_OFFSET: usize = tail_offset_of!(MapEntriesObject, records);
    pub(crate) const TUPLE_DATA_OFFSET: usize = tail_offset_of!(TupleObject, data);
    pub(crate) const INSTANCE_SLOTS_OFFSET: usize = tail_offset_of!(InstanceObject, slots);
    pub(crate) const BIGINT_LIMBS_OFFSET: usize = tail_offset_of!(BigIntObject, limbs);
    #[cfg(test)]
    pub(crate) const RUST_INSTANCE_SLOTS_OFFSET: usize = tail_offset_of!(RustInstanceObject, slots);

    #[inline]
    fn value_as_raw_ptr(raw: RawVal) -> *mut u8 {
        raw.as_ptr()
            .map_or(ptr::null_mut(), |p| p.addr().as_ptr().cast::<u8>())
    }

    #[inline]
    fn value_layout(raw: RawVal) -> Option<ObjectLayout> {
        raw.as_ptr()
            .map(|p| unsafe { (*p.addr().as_ptr().cast::<ObjectHeader>()).layout })
    }

    #[inline]
    pub(crate) fn value_layout_pub(raw: RawVal) -> Option<ObjectLayout> {
        value_layout(raw)
    }

    #[inline]
    pub(crate) fn borrow_type_object<'a>(raw: RawVal) -> Option<&'a bex2_heap_types::TypeObject> {
        if value_layout(raw) != Some(ObjectLayout::Type) {
            return None;
        }
        let ptr = value_as_raw_ptr(raw);
        if ptr.is_null() {
            return None;
        }
        Some(unsafe { &*ptr.cast::<bex2_heap_types::TypeObject>() })
    }

    #[inline]
    pub(crate) unsafe fn array_storage_data_ptr(raw: *mut u8) -> *mut SharedValue {
        unsafe { raw.add(ARRAY_STORAGE_DATA_OFFSET).cast::<SharedValue>() }
    }

    #[inline]
    pub(crate) unsafe fn map_entries_records_ptr(raw: *mut u8) -> *mut MapRecord {
        unsafe { raw.add(MAP_ENTRIES_RECORDS_OFFSET).cast::<MapRecord>() }
    }

    #[inline]
    pub(crate) unsafe fn map_entries_hashes_ptr(raw: *mut u8, cap: usize) -> *mut u32 {
        unsafe {
            raw.add(MAP_ENTRIES_RECORDS_OFFSET + cap * size_of::<MapRecord>())
                .cast::<u32>()
        }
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
        let Some(layout) = value_layout(raw) else {
            return "";
        };
        let ptr = value_as_raw_ptr(raw);
        match layout {
            ObjectLayout::SmolString => {
                let obj = unsafe { &*ptr.cast::<SmolStringObject>() };
                let len = usize::from(obj.len).min(SmolStringObject::MAX_LEN);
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
                shared.get(start..end).unwrap_or("")
            }
            _ => "",
        }
    }

    #[inline]
    pub fn str_char_len(raw: RawVal) -> usize {
        let Some(layout) = value_layout(raw) else {
            return 0;
        };
        let ptr = value_as_raw_ptr(raw);
        match layout {
            ObjectLayout::SmolString => borrow_str(raw).chars().count(),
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
            _ => 0,
        }
    }

    #[inline]
    pub fn str_byte_len(raw: RawVal) -> usize {
        let Some(layout) = value_layout(raw) else {
            return 0;
        };
        let ptr = value_as_raw_ptr(raw);
        match layout {
            ObjectLayout::SmolString => {
                usize::from(unsafe { &*ptr.cast::<SmolStringObject>() }.len)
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
            _ => 0,
        }
    }

    #[inline]
    pub fn borrow_bytes<'a>(raw: RawVal) -> &'a [u8] {
        if value_layout(raw) == Some(ObjectLayout::Bytes) {
            let ptr = value_as_raw_ptr(raw);
            let obj = unsafe { &*ptr.cast::<BytesObject>() };
            obj.text.as_deref().unwrap_or(&[])
        } else {
            &[]
        }
    }

    #[inline]
    pub fn read_bigint_le_bytes(raw: RawVal) -> Vec<u8> {
        if let Some(i) = raw.as_int() {
            return i.to_le_bytes().to_vec();
        }
        if value_layout(raw) != Some(ObjectLayout::BigInt) {
            return Vec::new();
        }
        let ptr = value_as_raw_ptr(raw);
        let Some(nn) = NonNull::new(ptr.cast::<()>()) else {
            return Vec::new();
        };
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
    fn snapshot_array(raw: RawVal) -> (usize, Option<ThinPtr<ArrayStorageObject>>) {
        if value_layout(raw) != Some(ObjectLayout::Array) {
            return (0, None);
        }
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
        let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
        Some(unsafe { (*data.add(idx)).get_relaxed() })
    }

    #[inline]
    pub fn map_len(raw: RawVal) -> usize {
        if value_layout(raw) != Some(ObjectLayout::Map) {
            return 0;
        }
        let ptr = value_as_raw_ptr(raw);
        unsafe { (*ptr.cast::<MapObject>()).len as usize }
    }

    #[inline]
    pub fn map_entry(raw: RawVal, idx: usize) -> Option<(RawVal, RawVal)> {
        if value_layout(raw) != Some(ObjectLayout::Map) {
            return None;
        }
        let ptr = value_as_raw_ptr(raw);
        let map = ptr.cast::<MapObject>();
        let entries_ptr = unsafe { (*map).entries };
        let cap = usize::try_from(unsafe { *entries_ptr.as_ref().capacity() }).unwrap_or(0);
        if cap == 0 {
            return None;
        }
        let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
        let used = (unsafe { (*map).used } as usize).min(cap);
        let records = unsafe { map_entries_records_ptr(entries_raw) };
        let hashes = unsafe { map_entries_hashes_ptr(entries_raw, cap) };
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
        let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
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
        if value_layout(raw) != Some(ObjectLayout::Map) {
            return Vec::new();
        }
        let ptr = value_as_raw_ptr(raw);
        let map = ptr.cast::<MapObject>();
        let len = unsafe { (*map).len as usize };
        let entries_ptr = unsafe { (*map).entries };
        let cap = usize::try_from(unsafe { *entries_ptr.as_ref().capacity() }).unwrap_or(0);
        if cap == 0 {
            return Vec::new();
        }
        let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
        let used = (unsafe { (*map).used } as usize).min(cap);
        let records = unsafe { map_entries_records_ptr(entries_raw) };
        let hashes = unsafe { map_entries_hashes_ptr(entries_raw, cap) };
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
        if value_layout(raw) != Some(ObjectLayout::Tuple) {
            return 0;
        }
        let ptr = value_as_raw_ptr(raw);
        let Some(nn) = NonNull::new(ptr.cast::<()>()) else {
            return 0;
        };
        let tup = unsafe { ThinPtr::<TupleObject>::from_addr(nn) };
        unsafe { *tup.as_ref().len() as usize }
    }

    #[inline]
    pub fn tuple_get_opt(raw: RawVal, idx: usize) -> Option<RawVal> {
        if value_layout(raw) != Some(ObjectLayout::Tuple) {
            return None;
        }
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

    pub fn take_map<K: FromRawVal, V: FromRawVal>(ctx: *mut BamlCtx, raw: RawVal) -> Vec<(K, V)> {
        take_map_with(ctx, raw, K::from_raw, V::from_raw)
    }

    #[inline]
    pub fn instance_get_field(raw: RawVal, idx: usize) -> RawVal {
        if value_layout(raw) != Some(ObjectLayout::Instance) {
            return RawVal::NULL;
        }
        let ptr = value_as_raw_ptr(raw);
        let Some(nn) = NonNull::new(ptr.cast::<()>()) else {
            return RawVal::NULL;
        };
        let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
        let inst_ref = unsafe { inst.as_ref() };
        let type_args = usize::from(*inst_ref.type_args());
        let total = type_args + usize::from(*inst_ref.fields());
        let slot_idx = type_args + idx;
        if slot_idx < total {
            let slots = unsafe { instance_slots_ptr(ptr) };
            unsafe { (*slots.add(slot_idx)).get_relaxed() }
        } else {
            RawVal::NULL
        }
    }

    /// Byte offset of `MutatorHeader::card_table_bias` inside `OSWorker` (`*mut BamlCtx`).
    /// SYNC: must match `bex2_abi::OS_WORKER_CARD_TABLE_BIAS_OFFSET` (verified in `bex2_runtime/tests/runtime_tests.rs`).
    pub const CARD_TABLE_BIAS_OFFSET: usize = 32;

    /// Log2 of the 512-byte generational GC card size (`slot_addr >> CARD_SHIFT`).
    /// SYNC: must match `bex2_heap::CARD_SHIFT` (verified in `bex2_runtime/tests/runtime_tests.rs`).
    pub const CARD_SHIFT: usize = 9;

    #[inline]
    pub fn instance_set_field(ctx: *mut BamlCtx, raw: RawVal, idx: usize, val: RawVal) {
        if value_layout(raw) != Some(ObjectLayout::Instance) {
            return;
        }
        let ptr = value_as_raw_ptr(raw);
        let Some(nn) = NonNull::new(ptr.cast::<()>()) else {
            return;
        };
        let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
        let inst_ref = unsafe { inst.as_ref() };
        let type_args = usize::from(*inst_ref.type_args());
        let total = type_args + usize::from(*inst_ref.fields());
        let slot_idx = type_args + idx;
        if slot_idx < total {
            let slots = unsafe { instance_slots_ptr(ptr) };
            let slot_ptr = unsafe { slots.add(slot_idx) };
            unsafe { (*slot_ptr).store_pub_unbarriered(val) };
            // Generational 512B conditional card-table write barrier:
            // SYNC: `OSWorker` (`MutatorHeader`) stores `card_table_bias` at `CARD_TABLE_BIAS_OFFSET` (+32).
            if val.is_object() && !ctx.is_null() {
                unsafe {
                    let ct_bias = *ctx
                        .cast::<u8>()
                        .add(CARD_TABLE_BIAS_OFFSET)
                        .cast::<*mut u8>();
                    if !ct_bias.is_null() {
                        let card = ct_bias.add((slot_ptr as usize) >> CARD_SHIFT);
                        if *card != 0 {
                            *card = 0;
                        }
                    }
                }
            }
        }
    }

    #[inline]
    pub fn alloc_instance_by_class(
        ctx: *mut BamlCtx,
        class_ptr: *const u8,
        fields: &[RawVal],
    ) -> RawVal {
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
    pub fn enum_discriminant(raw: RawVal) -> i64 {
        if value_layout(raw) == Some(ObjectLayout::EnumVariant) {
            let ptr = value_as_raw_ptr(raw);
            i64::from(unsafe { (*ptr.cast::<EnumVariantObject>()).index })
        } else {
            0
        }
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    pub fn alloc_enum_by_ptr(enum_ptr: *const u8, discriminant: i64) -> RawVal {
        let Some(nn) = NonNull::new(enum_ptr.cast_mut().cast::<()>()) else {
            return RawVal::NULL;
        };
        let en = unsafe { ThinPtr::<EnumObject>::from_addr(nn) };
        let variants = unsafe { en.as_ref().variants() };
        let Ok(idx) = usize::try_from(discriminant) else {
            return RawVal::NULL;
        };
        let Some(&ev) = variants.get(idx) else {
            return RawVal::NULL;
        };
        let raw_tag = unsafe { ev.as_ref().type_tag }.raw();
        let tag = u32::try_from(raw_tag).map_or_else(
            |_| TruncatedTypeTag::from_raw(TAG_TRUNC_ENUM.raw() as u32),
            TruncatedTypeTag::from_raw,
        );
        unsafe { RawVal::object(tag, ev.cast::<Object>()) }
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
        if value_layout(raw) != Some(ObjectLayout::RustInstance) {
            return ptr::null();
        }
        let ptr = value_as_raw_ptr(raw);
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
    pub fn box_rust_class_by_class<T: Send + Sync + 'static>(
        ctx: *mut BamlCtx,
        class_ptr: *const u8,
        value: T,
    ) -> RawVal {
        let erased: ErasedArc = Arc::new(value);
        let raw_ptr = Box::into_raw(Box::new(erased)).cast::<c_void>();
        let mut out = RawVal::NULL;
        unsafe {
            ffi::baml_native_rt_alloc_rust_class_by_class(
                ctx,
                class_ptr,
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
    pub fn write_rust_class_by_class<T: Send + Sync + 'static>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        class_ptr: *const u8,
        val: T,
    ) {
        write_out(out, box_rust_class_by_class(ctx, class_ptr, val));
    }

    #[inline]
    pub fn write_rust_class_result_by_class<T: Send + Sync + 'static, E: IntoThrownRawVal>(
        ctx: *mut BamlCtx,
        out: *mut RawVal,
        class_ptr: *const u8,
        res: Result<T, E>,
    ) {
        match res {
            Ok(val) => write_out(out, box_rust_class_by_class(ctx, class_ptr, val)),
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
        let mark = unsafe { ffi::baml_native_rt_root_mark(ctx) };
        ASYNC_ENTRY_MARK.with(|cell| cell.set(Some(mark)));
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
    pub fn alloc_instance_rooted_by_class<'s, S: super::GcScope<'s>, M>(
        cx: &mut S,
        class_ptr: *const u8,
        fields: &[RawVal],
    ) -> Root<'s, M> {
        let ctx = cx.__ctx_ptr();
        let raw = alloc_instance_by_class(ctx, class_ptr, fields);
        let slot = push_root_raw(ctx, raw);
        Root::from_slot(slot)
    }

    #[inline]
    pub fn alloc_rust_instance_by_class<'s, S: super::GcScope<'s>, M, T: Send + Sync + 'static>(
        cx: &mut S,
        class_ptr: *const u8,
        value: T,
    ) -> Root<'s, M> {
        let ctx = cx.__ctx_ptr();
        let raw = box_rust_class_by_class(ctx, class_ptr, value);
        let slot = push_root_raw(ctx, raw);
        Root::from_slot(slot)
    }

    #[inline]
    #[allow(clippy::needless_pass_by_value)]
    pub fn get_rust_state<'s, S: super::GcScope<'s>, M, T: Send + Sync + 'static>(
        cx: &S,
        instance: Root<'s, M>,
    ) -> &'s T {
        let raw = get_root_raw(cx.__ctx_ptr(), instance.slot());
        borrow_rust_class::<T>(raw)
    }

    #[inline]
    #[allow(clippy::needless_pass_by_value)]
    pub fn share_rust_state<'s, S: super::GcScope<'s>, M, T: Send + Sync + 'static>(
        cx: &S,
        instance: Root<'s, M>,
    ) -> Arc<T> {
        let raw = get_root_raw(cx.__ctx_ptr(), instance.slot());
        share_rust_class::<T>(raw)
    }

    // ── Direct-Poll Async Wrappers ───────────────────────────────────────────

    /// Stores an immediate synchronous completion result into `worker.ext.async_fast_result`
    /// and returns null (`op_ptr == null`) so compiled code skips `baml_rt_async_await`.
    #[inline]
    pub fn set_async_fast_result(ctx: *mut BamlCtx, val: RawVal) -> *mut c_void {
        unsafe { ffi::baml_native_rt_set_async_fast_result(ctx, &raw const val) }
    }

    /// Returns `true` if the active `BexTask` on `ctx` currently has its cancel flag set.
    #[inline]
    pub fn task_is_cancelled(ctx: *mut BamlCtx) -> bool {
        unsafe { ffi::baml_native_rt_task_is_cancelled(ctx) != 0 }
    }

    /// Allocates a BAML `uint8array` (`BytesObject`) directly from `bytes`.
    #[inline]
    pub fn alloc_bytes_raw(ctx: *mut BamlCtx, bytes: &[u8]) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { ffi::baml_native_rt_alloc_bytes(ctx, bytes.as_ptr(), bytes.len(), &raw mut out) };
        out
    }

    /// Sets an exception (or panic) on `ctx` and returns null (`op_ptr == null`).
    #[inline]
    pub fn set_exception_raw(ctx: *mut BamlCtx, err_raw: RawVal, is_panic: bool) -> *mut c_void {
        unsafe { ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic) };
        ptr::null_mut()
    }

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
            let poll_guard = PollCtxGuard::enter(ctx);
            unsafe { ffi::baml_native_rt_enter_native(ctx) };
            let polled = state.fut.as_mut().poll(cx);
            unsafe { ffi::baml_native_rt_exit_native(ctx) };
            drop(poll_guard);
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
            let poll_guard = PollCtxGuard::enter(ctx);
            unsafe { ffi::baml_native_rt_enter_native(ctx) };
            let polled = state.fut.as_mut().poll(cx);
            unsafe { ffi::baml_native_rt_exit_native(ctx) };
            drop(poll_guard);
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
        class_ptr: usize,
    }

    pub fn spawn_rust_class_async_by_class<F, T>(
        ctx: *mut BamlCtx,
        class_ptr: *const u8,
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
                    write_out(
                        out,
                        box_rust_class_by_class(ctx, state.class_ptr as *const u8, val),
                    );
                    ASYNC_DONE
                }
            }
        }

        let state = Box::new(RustClassAsyncState {
            fut: Box::pin(fut),
            class_ptr: class_ptr as usize,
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

    pub fn spawn_rust_class_async_result_by_class<F, T, E>(
        ctx: *mut BamlCtx,
        class_ptr: *const u8,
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
                    write_out(
                        out,
                        box_rust_class_by_class(ctx, state.class_ptr as *const u8, val),
                    );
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
            class_ptr: class_ptr as usize,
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

    struct GcAsyncState<F> {
        fut: Pin<Box<F>>,
        start_ctx: usize,
        start_mark: Option<usize>,
    }

    pub fn spawn_gc_async<F, T, E>(ctx: *mut BamlCtx, fut: F) -> *mut c_void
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
            let state = unsafe { &mut *state_ptr.cast::<GcAsyncState<F>>() };
            let cx = unsafe { &mut *waker_cx.cast::<Context<'_>>() };
            let poll_mark = unsafe { ffi::baml_native_rt_root_mark(ctx) };
            let entry_mark = if ctx as usize == state.start_ctx {
                state.start_mark.take()
            } else {
                None
            };
            let restore_mark = entry_mark.unwrap_or(poll_mark);
            let poll_guard = PollCtxGuard::enter(ctx);
            let polled = state.fut.as_mut().poll(cx);
            drop(poll_guard);
            match polled {
                Poll::Pending => {
                    unsafe { ffi::baml_native_rt_pop_roots_to(ctx, restore_mark) };
                    ASYNC_WAIT
                }
                Poll::Ready(Ok(val)) => {
                    let raw = val.to_raw(ctx);
                    unsafe { ffi::baml_native_rt_pop_roots_to(ctx, restore_mark) };
                    write_out(out, raw);
                    ASYNC_DONE
                }
                Poll::Ready(Err(err)) => {
                    let (err_raw, is_panic) = err.into_thrown_raw(ctx);
                    unsafe { ffi::baml_native_rt_pop_roots_to(ctx, restore_mark) };
                    unsafe {
                        ffi::baml_native_rt_set_exception(ctx, &raw const err_raw, is_panic);
                    }
                    write_out(out, RawVal::NULL);
                    ASYNC_THREW
                }
            }
        }

        let start_mark = ASYNC_ENTRY_MARK.with(Cell::take);
        let state = Box::new(GcAsyncState {
            fut: Box::pin(fut),
            start_ctx: ctx as usize,
            start_mark,
        });
        unsafe {
            ffi::baml_native_rt_async_start(
                ctx,
                Box::into_raw(state).cast::<c_void>(),
                poll_fn::<F, T, E>,
                drop_boxed_state::<GcAsyncState<F>>,
            )
        }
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
        SharedValue, SmolStringObject, StringHash, StringObject, StringSliceObject, ThinPtr,
        TombstoneObject, TruncatedTypeTag, TupleObject, TupleSlot, TypeObject, TypeTag, Value,
        write_header,
    };

    use super::*;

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
        let smol = SmolStringObject::new("héllo🌍").expect("smol string fits");
        let smol_val = obj_val(&raw const smol);
        assert_eq!(__glue::borrow_str(smol_val), "héllo🌍");
        assert_eq!(__glue::str_char_len(smol_val), 6);
        assert_eq!(__glue::str_byte_len(smol_val), "héllo🌍".len());

        let text = "hello, 🌍 world from heap string!";
        let shared = SharedStr::from(text);
        let heap_str = StringObject::new(
            StringHash::zero(),
            text.len() as u64,
            text.chars().count() as u64,
            Some(shared.clone()),
        );
        let heap_val = obj_val(&raw const heap_str);
        assert_eq!(__glue::borrow_str(heap_val), text);
        assert_eq!(__glue::str_char_len(heap_val), text.chars().count());
        assert_eq!(__glue::str_byte_len(heap_val), text.len());

        let slice_obj = StringSliceObject::new(StringHash::zero(), 4, 1, Some(shared), 7);
        let slice_val = obj_val(&raw const slice_obj);
        assert_eq!(__glue::borrow_str(slice_val), "🌍");
        assert_eq!(__glue::str_char_len(slice_val), 1);
        assert_eq!(__glue::str_byte_len(slice_val), 4);

        let bytes_obj = BytesObject::new(&[1_u8, 2, 3, 255]);
        let bytes_val = obj_val(&raw const bytes_obj);
        assert_eq!(__glue::borrow_bytes(bytes_val), &[1_u8, 2, 3, 255]);
    }

    #[test]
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
        assert_eq!(__glue::array_len(arr_val), 3);
        assert_eq!(
            __glue::array_get(arr_val, 0).and_then(Value::as_int),
            Some(10)
        );
        assert_eq!(
            __glue::array_get(arr_val, 2).and_then(Value::as_int),
            Some(30)
        );
        assert!(__glue::array_get(arr_val, 3).is_none());
        assert_eq!(
            Vec::<i64>::from_raw(ptr::null_mut(), arr_val),
            vec![10, 20, 30]
        );
        unsafe { dealloc(st_raw, st_layout) };

        // MapObject + MapEntriesObject (with a deleted tombstone in the middle)
        let cap = 3usize;
        let me_size = align_up_16(
            __glue::MAP_ENTRIES_RECORDS_OFFSET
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
            let recs = __glue::map_entries_records_ptr(me_raw);
            let hashes = __glue::map_entries_hashes_ptr(me_raw, cap);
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
        let mut map_obj = MapObject::new(dummy_ty, dummy_ty, me_ptr);
        map_obj.len = 2;
        map_obj.used = 3;
        let map_val = obj_val(&raw const map_obj);
        assert_eq!(__glue::map_len(map_val), 2);
        assert_eq!(
            __glue::map_entry(map_val, 0).map(|(k, v)| (k.as_int(), v.as_int())),
            Some((Some(1), Some(100)))
        );
        assert_eq!(
            __glue::map_entry(map_val, 1).map(|(k, v)| (k.as_int(), v.as_int())),
            Some((Some(2), Some(200)))
        );
        assert!(__glue::map_entry(map_val, 2).is_none());
        assert_eq!(
            __glue::take_map::<i64, i64>(ptr::null_mut(), map_val),
            vec![(1, 100), (2, 200)]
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
        assert_eq!(__glue::tuple_len(tup_val), 2);
        assert_eq!(
            __glue::tuple_get_opt(tup_val, 0).and_then(Value::as_int),
            Some(7)
        );
        assert_eq!(
            __glue::tuple_get_opt(tup_val, 1).and_then(Value::as_boolean),
            Some(true)
        );
        assert!(__glue::tuple_get_opt(tup_val, 2).is_none());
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
            EnumVariantAttributes {
                description: None,
                alias: None,
                json_rename: None,
                skip: false,
                other: (),
            },
        );
        let ev_val = obj_val(&raw const ev);
        assert_eq!(__glue::enum_discriminant(ev_val), 2);

        // EnumObject + zero-FFI `alloc_enum_by_ptr`
        let enum_variants_off = {
            #[repr(C, align(16))]
            struct Scratch([u8; 256]);
            let scratch = Scratch([0; 256]);
            let base = &raw const scratch;
            let wide =
                ptr::slice_from_raw_parts(base.cast::<TombstoneObject>(), 0) as *const EnumObject;
            unsafe {
                (&raw const (*wide).variants)
                    .cast::<u8>()
                    .offset_from_unsigned(base.cast::<u8>())
            }
        };
        let en_size = align_up_16(enum_variants_off + size_of::<ThinPtr<EnumVariantObject>>());
        let en_layout = Layout::from_size_align(en_size, 16).unwrap();
        let en_raw = unsafe { alloc_zeroed(en_layout) };
        unsafe {
            write_header(en_raw, ObjectLayout::Enum);
            let prefix = ptr::slice_from_raw_parts_mut(en_raw.cast::<TombstoneObject>(), 0)
                as *mut EnumObject;
            (&raw mut (*prefix).count).write(1);
            (&raw mut (*prefix).type_tag).write(TypeTag::from_raw(99));
            let ev_thin = ThinPtr::<EnumVariantObject>::from_addr(NonNull::new_unchecked(
                (&raw const ev).cast_mut().cast(),
            ));
            en_raw
                .add(enum_variants_off)
                .cast::<ThinPtr<EnumVariantObject>>()
                .write(ev_thin);
        }
        let roundtrip_ev = __glue::alloc_enum_by_ptr(en_raw.cast_const(), 0);
        assert_eq!(__glue::enum_discriminant(roundtrip_ev), 2);
        assert_eq!(roundtrip_ev.to_words()[0] & 0xFFFF_FFFF, 99);
        assert!(__glue::alloc_enum_by_ptr(en_raw.cast_const(), 1).is_null());
        assert!(__glue::alloc_enum_by_ptr(en_raw.cast_const(), -1).is_null());
        assert!(__glue::alloc_enum_by_ptr(ptr::null(), 0).is_null());
        unsafe { dealloc(en_raw, en_layout) };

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
            (*slots.add(0)).store_pub_unbarriered(Value::NULL); // type arg 0
            (*slots.add(1)).store_pub_unbarriered(Value::int(41)); // field 0
            (*slots.add(2)).store_pub_unbarriered(Value::int(99)); // field 1
        }
        let inst_val = obj_val(inst_raw);
        assert_eq!(__glue::instance_get_field(inst_val, 0).as_int(), Some(41));
        assert_eq!(__glue::instance_get_field(inst_val, 1).as_int(), Some(99));
        assert!(__glue::instance_get_field(inst_val, 2).is_null());
        __glue::instance_set_field(ptr::null_mut(), inst_val, 0, Value::int(42));
        assert_eq!(__glue::instance_get_field(inst_val, 0).as_int(), Some(42));
        unsafe { dealloc(inst_raw, inst_layout) };

        // BigIntObject (two's-complement LE limbs)
        let bi_size = align_up_16(__glue::BIGINT_LIMBS_OFFSET + 2 * size_of::<u64>());
        let bi_layout = Layout::from_size_align(bi_size, 16).unwrap();
        let bi_raw = unsafe { alloc_zeroed(bi_layout) };
        unsafe {
            write_header(bi_raw, ObjectLayout::BigInt);
            let prefix = ptr::slice_from_raw_parts_mut(bi_raw.cast::<TombstoneObject>(), 0)
                as *mut BigIntObject;
            (&raw mut (*prefix).limb_count).write(2);
            let limbs = __glue::bigint_limbs_ptr(bi_raw);
            limbs.add(0).write(0x0807_0605_0403_0201);
            limbs.add(1).write(0x0000_0000_0000_0009);
        }
        let bi_val = obj_val(bi_raw);
        let decoded = BigInt::from_raw(ptr::null_mut(), bi_val);
        assert_eq!(
            decoded.0,
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0, 0, 0, 0, 0, 0]
        );
        unsafe { dealloc(bi_raw, bi_layout) };

        // RustInstanceObject
        let ri_size = align_up_16(__glue::RUST_INSTANCE_SLOTS_OFFSET);
        let ri_layout = Layout::from_size_align(ri_size, 16).unwrap();
        let ri_raw = unsafe { alloc_zeroed(ri_layout) };
        let erased: Arc<dyn StdAny + Send + Sync> = Arc::new(1234_i64);
        let boxed = Box::into_raw(Box::new(erased)).cast::<c_void>();
        unsafe {
            write_header(ri_raw, ObjectLayout::RustInstance);
            let prefix = ptr::slice_from_raw_parts_mut(ri_raw.cast::<TombstoneObject>(), 0)
                as *mut RustInstanceObject;
            (&raw mut (*prefix).type_args).write(0);
            (&raw mut (*prefix).payload).write(RustInstanceData::new(boxed, None));
        }
        let ri_val = obj_val(ri_raw);
        assert_eq!(*__glue::borrow_rust_class::<i64>(ri_val), 1234);
        assert_eq!(*__glue::share_rust_class::<i64>(ri_val), 1234);
        unsafe {
            drop(Box::from_raw(boxed.cast::<Arc<dyn StdAny + Send + Sync>>()));
            dealloc(ri_raw, ri_layout);
        }
    }

    #[test]
    fn gc_scope_and_rust_class_backing_compile_uniformly() {
        struct DummyMarker;
        struct DummyState(i64);
        impl RustClassBacking for DummyState {
            type Marker = DummyMarker;
        }

        fn inspect_in_any_scope<'s, S: GcScope<'s>>(cx: &S, v: Value) -> Option<ObjectLayout> {
            cx.value_layout(v)
        }

        fn _assert_rust_ref_and_arc<'s, S: GcScope<'s>>(
            cx: &S,
            r: &Root<'s, DummyMarker>,
        ) -> (i64, Arc<DummyState>) {
            let v = cx.rust_ref::<DummyState>(r).0;
            let a = cx.rust_arc::<DummyState>(r);
            (v, a)
        }

        let scope = Scope {
            ctx: 0,
            mark: 0,
            _marker: PhantomData,
        };
        let async_scope = AsyncScope {
            ctx: 0,
            _marker: PhantomData,
        };
        assert_eq!(inspect_in_any_scope(&scope, Value::int(7)), None);
        assert_eq!(inspect_in_any_scope(&async_scope, Value::int(7)), None);
        let _ = _assert_rust_ref_and_arc::<Scope<'_>>;
        let _ = _assert_rust_ref_and_arc::<AsyncScope<'_>>;
    }
}

//! BEP-092 Rust native runtime API types and glue helpers (stub implementation).
//!
//! This crate defines the public types referenced by generated `baml_bindings_*`
//! and `baml_glue_*` crates so generated `baml_native/` workspaces compile and
//! typecheck end-to-end under `cargo check`. Every runtime operation currently
//! panics with `todo!()` until the native runtime C ABI is wired.

use std::{future::Future, marker::PhantomData, sync::Arc};

/// Opaque C-ABI value word (aligned with a 64-bit NaN-boxed runtime slot).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RawVal(pub u64);

/// Opaque runtime/task context pointer passed across the native C ABI.
#[repr(C)]
pub struct BamlCtx {
    _private: [u8; 0],
}

/// Synchronous GC scope (`//rust:gc`).
pub struct Scope<'s> {
    _ctx: usize,
    _marker: PhantomData<&'s mut ()>,
}

/// Async GC scope (`//rust:gc` + `//rust:async`).
///
/// `Send` so `async fn` bodies taking `&mut AsyncScope<'s>` produce `Send` futures.
pub struct AsyncScope<'s> {
    _ctx: usize,
    _marker: PhantomData<&'s mut ()>,
}

type MarkerFn<M> = fn() -> *const M;

/// Rooted handle to a BAML heap value of marker type `M`.
pub struct Root<'s, M: ?Sized> {
    slot: u64,
    _marker: PhantomData<(&'s (), MarkerFn<M>)>,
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
    _raw: RawVal,
    _marker: PhantomData<&'s ()>,
}

/// Dynamic thrown value (for generic `throws E` / `throws unknown` under `//rust:gc`).
#[derive(Debug)]
pub struct Thrown<'s>(pub Root<'s, Any>);

#[cfg(test)]
mod tests {
    use super::*;

    const fn assert_send<T: Send>() {}
    const fn assert_sync<T: Sync>() {}

    #[test]
    fn async_gc_types_are_send() {
        assert_send::<AsyncScope<'_>>();
        assert_send::<Root<'_, Str>>();
        assert_sync::<Root<'_, Str>>();
        assert_send::<Type<'_>>();
        assert_sync::<Type<'_>>();
        assert_send::<Thrown<'_>>();
    }
}

/// Placeholder owned arbitrary-precision integer type (replaced by `num_bigint::BigInt`
/// once the runtime ABI is wired; kept zero-dependency here for fast offline builds).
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
pub struct Array<M: ?Sized>(PhantomData<fn() -> *const M>);

/// Marker for BAML `map<K, V>`.
pub struct Map<K: ?Sized, V: ?Sized>(PhantomData<fn() -> (*const K, *const V)>);

/// Marker for BAML function values.
pub struct Func<A: ?Sized, R: ?Sized>(PhantomData<fn() -> (*const A, *const R)>);

// ── Hidden glue helpers called by generated `baml_glue_<pkg>_<crate>` crates ─

#[doc(hidden)]
pub mod __glue {
    use super::{Arc, AsyncScope, BamlCtx, Future, RawVal, Root, Scope, Type};

    #[inline]
    pub fn borrow_str<'a>(_raw: RawVal) -> &'a str {
        todo!("baml_native_rt::__glue::borrow_str not yet implemented")
    }

    #[inline]
    pub fn borrow_bytes<'a>(_raw: RawVal) -> &'a [u8] {
        todo!("baml_native_rt::__glue::borrow_bytes not yet implemented")
    }

    #[inline]
    pub fn take_owned<T>(_ctx: *mut BamlCtx, _raw: RawVal) -> T {
        todo!("baml_native_rt::__glue::take_owned not yet implemented")
    }

    #[inline]
    pub fn borrow_rust_class<'a, T: Send + Sync + 'static>(_raw: RawVal) -> &'a T {
        todo!("baml_native_rt::__glue::borrow_rust_class not yet implemented")
    }

    #[inline]
    pub fn share_rust_class<T: Send + Sync + 'static>(_raw: RawVal) -> Arc<T> {
        todo!("baml_native_rt::__glue::share_rust_class not yet implemented")
    }

    #[inline]
    pub fn box_rust_class<T: Send + Sync + 'static>(_ctx: *mut BamlCtx, _val: T) -> RawVal {
        todo!("baml_native_rt::__glue::box_rust_class not yet implemented")
    }

    #[inline]
    pub fn return_owned<T>(_ctx: *mut BamlCtx, _val: T) -> RawVal {
        todo!("baml_native_rt::__glue::return_owned not yet implemented")
    }

    #[inline]
    pub fn return_owned_result<T, E>(_ctx: *mut BamlCtx, _res: Result<T, E>) -> RawVal {
        todo!("baml_native_rt::__glue::return_owned_result not yet implemented")
    }

    #[inline]
    pub fn return_rust_class_result<T: Send + Sync + 'static, E>(
        _ctx: *mut BamlCtx,
        _res: Result<T, E>,
    ) -> RawVal {
        todo!("baml_native_rt::__glue::return_rust_class_result not yet implemented")
    }

    #[inline]
    pub fn spawn_owned_async<F, T>(_ctx: *mut BamlCtx, _fut: F) -> RawVal
    where
        F: Future<Output = T> + Send + 'static,
    {
        todo!("baml_native_rt::__glue::spawn_owned_async not yet implemented")
    }

    #[inline]
    pub fn spawn_owned_async_result<F, T, E>(_ctx: *mut BamlCtx, _fut: F) -> RawVal
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
    {
        todo!("baml_native_rt::__glue::spawn_owned_async_result not yet implemented")
    }

    #[inline]
    pub fn spawn_rust_class_async<F, T>(_ctx: *mut BamlCtx, _fut: F) -> RawVal
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + Sync + 'static,
    {
        todo!("baml_native_rt::__glue::spawn_rust_class_async not yet implemented")
    }

    #[inline]
    pub fn spawn_rust_class_async_result<F, T, E>(_ctx: *mut BamlCtx, _fut: F) -> RawVal
    where
        F: Future<Output = Result<T, E>> + Send + 'static,
        T: Send + Sync + 'static,
    {
        todo!("baml_native_rt::__glue::spawn_rust_class_async_result not yet implemented")
    }

    #[inline]
    pub fn enter_scope<'s>(_ctx: *mut BamlCtx) -> &'s mut Scope<'s> {
        todo!("baml_native_rt::__glue::enter_scope not yet implemented")
    }

    #[inline]
    pub fn enter_async_scope<'s>(_ctx: *mut BamlCtx) -> &'s mut AsyncScope<'s> {
        todo!("baml_native_rt::__glue::enter_async_scope not yet implemented")
    }

    #[inline]
    pub fn finish_gc_sync<T, E>(_ctx: *mut BamlCtx, _res: Result<T, E>) -> RawVal {
        todo!("baml_native_rt::__glue::finish_gc_sync not yet implemented")
    }

    #[inline]
    pub fn spawn_gc_async<'s, F, T, E>(_ctx: *mut BamlCtx, _fut: F) -> RawVal
    where
        F: Future<Output = Result<T, E>> + Send + 's,
    {
        todo!("baml_native_rt::__glue::spawn_gc_async not yet implemented")
    }

    #[inline]
    pub fn root<'s, M: ?Sized>(_cx: &Scope<'s>, _raw: RawVal) -> Root<'s, M> {
        todo!("baml_native_rt::__glue::root not yet implemented")
    }

    #[inline]
    pub fn root_async<'s, M: ?Sized>(_cx: &AsyncScope<'s>, _raw: RawVal) -> Root<'s, M> {
        todo!("baml_native_rt::__glue::root_async not yet implemented")
    }

    #[inline]
    pub fn root_opt<'s, M: ?Sized>(_cx: &Scope<'s>, _raw: RawVal) -> Option<Root<'s, M>> {
        todo!("baml_native_rt::__glue::root_opt not yet implemented")
    }

    #[inline]
    pub fn root_opt_async<'s, M: ?Sized>(
        _cx: &AsyncScope<'s>,
        _raw: RawVal,
    ) -> Option<Root<'s, M>> {
        todo!("baml_native_rt::__glue::root_opt_async not yet implemented")
    }

    #[inline]
    pub fn root_type<'s>(_cx: &Scope<'s>, _raw: RawVal) -> Type<'s> {
        todo!("baml_native_rt::__glue::root_type not yet implemented")
    }

    #[inline]
    pub fn root_type_async<'s>(_cx: &AsyncScope<'s>, _raw: RawVal) -> Type<'s> {
        todo!("baml_native_rt::__glue::root_type_async not yet implemented")
    }

    #[inline]
    pub fn alloc_rust_instance<'s, M, T: Send + Sync + 'static>(
        _cx: &mut Scope<'s>,
        _value: T,
    ) -> Root<'s, M> {
        todo!("baml_native_rt::__glue::alloc_rust_instance not yet implemented")
    }

    #[inline]
    pub fn get_rust_state<M, T: Send + Sync + 'static>(_instance: Root<'_, M>) -> &T {
        todo!("baml_native_rt::__glue::get_rust_state not yet implemented")
    }

    #[inline]
    pub fn share_rust_state<M, T: Send + Sync + 'static>(_instance: Root<'_, M>) -> Arc<T> {
        todo!("baml_native_rt::__glue::share_rust_state not yet implemented")
    }
}

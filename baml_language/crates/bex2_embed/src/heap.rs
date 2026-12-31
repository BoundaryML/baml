//! GC-safe heap and value operations exposed to embedders via [`Worker`].
//!
//! Every layout-sensitive reader returns `Option` rather than asserting on a
//! mismatched value, and every container allocator roots its inputs across
//! internal allocations so embedders cannot hit moving-GC hazards.

use std::{
    marker::PhantomData,
    ptr::NonNull,
    sync::{Arc, atomic::Ordering},
};

pub use baml_type::{Literal, Name, RealizedFunctionParamTy, RealizedTy, TyTemplate};
pub use bex2_abi::{OSWorker, RtPanic, WellKnownClass};
use bex2_abi::{
    TAG_OBJ_TYPE, TrampolineFn, array_storage_data_ptr, enum_variant_to_value, instance_slots_ptr,
    tuple_data_ptr, value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    ArrayObject, BigIntObject, BoundMethodObject, ClosureObject, InstanceObject, MapObject, Object,
    RawFunctionObject, RealizedFunctionObject, TupleObject,
};
pub use bex2_heap_types::{
    ClassKind, ClassObject, EnumObject, EnumVariantObject, InterfaceObject, ObjectLayout,
    PackageObject, ThinPtr, TypeAliasObject, TypeHead, TypeObject, Value,
};
use bex2_scheduler::{extract_rust_handle_arc, snapshot_array_len_and_storage};

/// Stable handle to an immortal/static `ClassObject`.
pub type ClassRef = ThinPtr<ClassObject>;
/// Stable handle to an immortal/static `EnumObject`.
pub type EnumRef = ThinPtr<EnumObject>;
/// Stable handle to an immortal/interned `TypeObject`.
pub type TypeRef = ThinPtr<TypeObject>;

/// Zero-cost lifetime-branded handle to a GC root slot inside a [`RootScope`].
///
/// The invariant lifetime `'s` guarantees a `Root<'s>` cannot escape its scope
/// or be used against a different worker/scope.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Root<'s> {
    slot: usize,
    _brand: PhantomData<fn(&'s ()) -> &'s ()>,
}

/// RAII GC root scope bound to a live [`Worker`].
///
/// Restores the worker's root stack mark automatically on drop (including early
/// `return Err(...)` and unwinds), eliminating manual `root_mark` /
/// `pop_roots_to` pairing bugs.
pub struct RootScope<'s, 'a, 'w> {
    worker: &'a mut Worker<'w>,
    mark: usize,
    _brand: PhantomData<fn(&'s ()) -> &'s ()>,
}

impl<'s, 'w> RootScope<'s, '_, 'w> {
    /// Pushes `v` onto the worker's GC root stack and returns a scope-branded
    /// [`Root`] that cannot outlive this scope.
    #[inline]
    pub fn push(&mut self, v: Value) -> Root<'s> {
        Root {
            slot: self.worker.push_root(v),
            _brand: PhantomData,
        }
    }

    /// Reads the (possibly GC-relocated) `Value` stored in `root`.
    #[inline]
    #[must_use]
    pub fn get(&self, root: Root<'s>) -> Value {
        self.worker.get_root(root.slot)
    }

    /// Overwrites the `Value` stored in `root`.
    #[inline]
    pub fn set(&mut self, root: Root<'s>, v: Value) {
        self.worker.set_root(root.slot, v);
    }

    /// Borrows the underlying [`Worker`] for heap allocations or reads.
    ///
    /// Because [`Root`] is `Copy` and branded only by `'s`, callers can freely
    /// interleave `scope.worker().alloc_*()` with `scope.push(...)` and
    /// `scope.get(...)`.
    #[inline]
    pub fn worker(&mut self) -> &mut Worker<'w> {
        self.worker
    }
}

impl Drop for RootScope<'_, '_, '_> {
    #[inline]
    fn drop(&mut self) {
        self.worker.pop_roots_to(self.mark);
    }
}

/// Borrow of a live GC mutator (`OSWorker`) in `SAFEPOINT_RUNNING`.
///
/// Cannot be sent across threads or stored past the callback borrow.
pub struct Worker<'a> {
    os: &'a mut OSWorker,
}

impl<'a> Worker<'a> {
    /// Wraps a live `&mut OSWorker` in `SAFEPOINT_RUNNING`.
    #[inline]
    pub fn new(os: &'a mut OSWorker) -> Self {
        Self { os }
    }

    /// Underlying `&OSWorker` (for advanced low-level interop within the contract).
    #[inline]
    #[must_use]
    pub fn raw(&self) -> &OSWorker {
        self.os
    }

    /// Underlying `&mut OSWorker`.
    #[inline]
    pub fn raw_mut(&mut self) -> &mut OSWorker {
        self.os
    }

    /// Polls for a pending Stop-The-World GC safepoint.
    #[inline]
    pub fn poll_safepoint(&mut self) {
        self.os.poll_safepoint();
    }

    // ========================================================================
    // Root stack & external roots
    // ========================================================================

    /// Executes `f` inside an RAII lifetime-branded [`RootScope`].
    ///
    /// All roots pushed via `scope.push(v)` are automatically popped when `f`
    /// returns or unwinds, and the invariant `'s` lifetime makes returning or
    /// storing a [`Root`] outside `f` a compile-time error.
    #[inline]
    pub fn with_root_scope<R>(
        &mut self,
        f: impl for<'s> FnOnce(&mut RootScope<'s, '_, 'a>) -> R,
    ) -> R {
        let mark = self.root_mark();
        let mut scope = RootScope {
            worker: self,
            mark,
            _brand: PhantomData,
        };
        f(&mut scope)
    }

    #[inline]
    #[must_use]
    pub fn root_mark(&self) -> usize {
        self.os.root_mark()
    }

    #[inline]
    pub fn push_root(&mut self, v: Value) -> usize {
        self.os.push_root(v)
    }

    #[inline]
    #[must_use]
    pub fn get_root(&self, slot: usize) -> Value {
        self.os.get_root(slot)
    }

    #[inline]
    pub fn set_root(&mut self, slot: usize, v: Value) {
        self.os.set_root(slot, v);
    }

    #[inline]
    pub fn pop_roots_to(&mut self, mark: usize) {
        self.os.pop_roots_to(mark);
    }

    #[inline]
    #[must_use]
    pub fn external_root_mark(&self) -> usize {
        self.os.external_root_mark()
    }

    /// Registers an external `*mut Value` slot on the worker's external root stack.
    ///
    /// # Safety
    /// `slot` must remain valid and writable until popped via [`Self::pop_external_roots_to`].
    #[inline]
    pub unsafe fn push_external_root(&mut self, slot: *mut Value) {
        unsafe { self.os.push_external_value_root(slot) };
    }

    #[inline]
    pub fn pop_external_roots_to(&mut self, mark: usize) {
        self.os.pop_external_roots_to(mark);
    }

    // ========================================================================
    // Scalar allocators
    // ========================================================================

    #[inline]
    pub fn alloc_string(&mut self, s: &str) -> Value {
        self.os.alloc_string_val(s)
    }

    #[inline]
    pub fn alloc_bytes(&mut self, bytes: &[u8]) -> Value {
        self.os.alloc_bytes_val(bytes)
    }

    /// Allocates a `BigIntObject` from sign (`negative`) and little-endian
    /// unsigned magnitude bytes (`le_magnitude`).
    pub fn alloc_bigint(&mut self, negative: bool, le_magnitude: &[u8]) -> Value {
        let limbs = magnitude_le_to_twos_complement_limbs(negative, le_magnitude);
        self.os.alloc_bigint_val(&limbs)
    }

    // ========================================================================
    // Container allocators (GC-rooted across internal allocations)
    // ========================================================================

    /// Allocates a BAML list (`ArrayObject`) with element type `elem_ty` and
    /// elements `items`. Automatically roots `items` across internal allocations.
    pub fn alloc_list(&mut self, elem_ty: TypeRef, items: &[Value]) -> Value {
        self.with_root_scope(|scope| {
            let rooted: Vec<Root<'_>> = items.iter().map(|&item| scope.push(item)).collect();
            let arr = scope.worker().os.alloc_array_val(items.len(), elem_ty);
            let r_arr = scope.push(arr);
            for r_item in rooted {
                let live_arr = scope.get(r_arr);
                let live_item = scope.get(r_item);
                unsafe { bex2_runtime::ops::array_push(scope.worker().os, live_arr, live_item) };
            }
            scope.get(r_arr)
        })
    }

    /// Allocates a BAML map (`MapObject`) with key/value types and `entries`.
    /// Automatically roots all keys and values across internal allocations.
    pub fn alloc_map(
        &mut self,
        key_ty: TypeRef,
        val_ty: TypeRef,
        entries: &[(Value, Value)],
    ) -> Value {
        self.with_root_scope(|scope| {
            let rooted: Vec<(Root<'_>, Root<'_>)> = entries
                .iter()
                .map(|&(k, v)| (scope.push(k), scope.push(v)))
                .collect();
            let map = scope
                .worker()
                .os
                .alloc_map_val(entries.len(), key_ty, val_ty);
            let r_map = scope.push(map);
            for (r_k, r_v) in rooted {
                let live_map = scope.get(r_map);
                let live_k = scope.get(r_k);
                let live_v = scope.get(r_v);
                unsafe { bex2_runtime::ops::map_set(scope.worker().os, live_map, live_k, live_v) };
            }
            scope.get(r_map)
        })
    }

    /// Allocates a BAML tuple (`TupleObject`) with explicit per-slot types.
    /// Automatically roots all item values across allocation.
    pub fn alloc_tuple(&mut self, items: &[(TypeRef, Value)]) -> Value {
        self.with_root_scope(|scope| {
            let rooted: Vec<(TypeRef, Root<'_>)> =
                items.iter().map(|&(ty, v)| (ty, scope.push(v))).collect();
            let live: Vec<(TypeRef, Value)> =
                rooted.iter().map(|&(ty, r)| (ty, scope.get(r))).collect();
            scope.worker().os.alloc_tuple_val(&live)
        })
    }

    // ========================================================================
    // Object allocators
    // ========================================================================

    /// Allocates a BAML class instance with `type_args` and `fields`.
    /// Automatically roots `type_args` and `fields` across allocation.
    pub fn alloc_instance(
        &mut self,
        class: ClassRef,
        type_args: &[Value],
        fields: &[Value],
    ) -> Value {
        self.with_root_scope(|scope| {
            let r_tas: Vec<Root<'_>> = type_args.iter().map(|&ta| scope.push(ta)).collect();
            let r_fields: Vec<Root<'_>> = fields.iter().map(|&f| scope.push(f)).collect();
            let live_tas: Vec<Value> = r_tas.iter().map(|&r| scope.get(r)).collect();
            let live_fields: Vec<Value> = r_fields.iter().map(|&r| scope.get(r)).collect();
            let inst = unsafe {
                scope
                    .worker()
                    .os
                    .alloc_instance(class, &live_tas, &live_fields)
            };
            unsafe { bex2_heap::instance_to_value(inst) }
        })
    }

    /// Allocates a BAML enum variant value for `(en, variant_index)`.
    pub fn alloc_enum(&mut self, en: EnumRef, variant: u32) -> Value {
        let variants = unsafe { en.as_ref() }.variants();
        if let Some(&ev) = variants.get(variant as usize) {
            // EnumVariantObjects are immortal package-arena objects.
            unsafe { enum_variant_to_value(ev) }
        } else {
            Value::NULL
        }
    }

    /// Boxes a typed `Arc<T>` payload into a `RustInstanceObject` of `class`
    /// using BEP-092's [`bex2_heap_types::arc_payload_vtable`].
    pub fn box_rust<T: Send + Sync + 'static>(
        &mut self,
        class: ClassRef,
        payload: Arc<T>,
    ) -> Value {
        self.os.alloc_rust_arc(Some(class), payload)
    }

    /// Boxes a typed `Arc<T>` payload into a `RustInstanceObject` of the
    /// runtime's anonymous Rust class.
    pub fn box_rust_anonymous<T: Send + Sync + 'static>(&mut self, payload: Arc<T>) -> Value {
        self.os.alloc_rust_arc(None, payload)
    }

    // ========================================================================
    // Runtime types & reflection
    // ========================================================================

    /// Interns/allocates an immortal [`TypeRef`] for `ty`.
    pub fn type_of(&mut self, ty: RealizedTy<TypeHead>) -> TypeRef {
        self.os.alloc_type(None, ty)
    }

    /// Wraps a [`TypeRef`] as a BAML `Value`.
    #[inline]
    #[must_use]
    pub fn type_value(ty: TypeRef) -> Value {
        unsafe { Value::object(TAG_OBJ_TYPE, ty.cast::<Object>()) }
    }

    /// Extracts a [`TypeRef`] from a `TypeObject` [`Value`].
    #[must_use]
    pub fn value_as_type(v: Value) -> Option<TypeRef> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Type) {
            return None;
        }
        let raw = value_as_raw_ptr(v);
        NonNull::new(raw.cast::<()>()).map(|nn| unsafe { ThinPtr::<TypeObject>::from_addr(nn) })
    }

    /// Returns the runtime's sentinel `unknown` [`TypeRef`].
    #[inline]
    #[must_use]
    pub fn unknown_type(&self) -> TypeRef {
        self.os.sentinels().unknown_type
    }

    /// Returns `true` if `v` satisfies runtime type `ty` (`v is T`).
    pub fn is_type(&mut self, v: Value, ty: TypeRef) -> bool {
        unsafe { bex2_runtime::ops::is_type(self.os, v, ty.addr().as_ptr().cast::<TypeObject>()) }
    }

    /// Returns the runtime `TypeObject` [`Value`] of `v` (`reflect.Type.of_value`).
    pub fn type_of_value(&mut self, v: Value) -> Value {
        let mut out = Value::NULL;
        unsafe {
            bex2_runtime::reflect::type_class::reflect_type_of_value(
                std::ptr::from_mut(self.os),
                &raw const v,
                &raw mut out,
            );
        }
        out
    }

    /// Returns `true` if `subject` implements `iface` (`reflect.Type._implements`).
    pub fn type_implements(
        &mut self,
        subject: RealizedTy<TypeHead>,
        iface: RealizedTy<TypeHead>,
    ) -> bool {
        self.with_root_scope(|scope| {
            let s_ty = scope.worker().type_of(subject);
            let s_root = scope.push(Self::type_value(s_ty));
            let i_ty = scope.worker().type_of(iface);
            let argv = [scope.get(s_root), Self::type_value(i_ty)];
            let mut out = Value::NULL;
            unsafe {
                bex2_runtime::reflect::type_class::reflect_type_implements(
                    std::ptr::from_mut(scope.worker().os),
                    argv.as_ptr(),
                    &raw mut out,
                );
            }
            out.as_boolean().unwrap_or(false)
        })
    }

    /// Watches a settled `FutureObject` value until GC, invoking `on_unobserved`
    /// if collected without being awaited or `on_observed` otherwise.
    ///
    /// Returns `false` (and does not register) if `future` is not a `FutureObject`.
    ///
    /// # Safety
    /// `data` must remain valid for `on_unobserved` / `on_observed`, which may
    /// execute on any GC/teardown thread until exactly one callback runs.
    pub unsafe fn watch_future(
        &self,
        future: Value,
        on_unobserved: unsafe extern "C" fn(*mut std::ffi::c_void),
        on_observed: unsafe extern "C" fn(*mut std::ffi::c_void),
        data: *mut std::ffi::c_void,
    ) -> bool {
        if unsafe { value_layout(future) } != Some(ObjectLayout::Future) {
            return false;
        }
        let ptr = unsafe { future.as_object().cast::<bex2_heap_types::FutureObject>() };
        unsafe { self.os.watch_future(ptr, on_unobserved, on_observed, data) };
        true
    }
    // ========================================================================
    // Layout-checked readers
    // ========================================================================

    #[inline]
    #[must_use]
    pub fn layout(v: Value) -> Option<ObjectLayout> {
        unsafe { value_layout(v) }
    }

    /// Returns the [`ClassRef`] of an `InstanceObject` or `RustInstanceObject`.
    #[must_use]
    pub fn class_of(v: Value) -> Option<ClassRef> {
        match unsafe { value_layout(v) } {
            Some(ObjectLayout::Instance) => {
                let inst = unsafe { v.as_object().cast::<InstanceObject>().as_ref() };
                Some(*inst.class())
            }
            Some(ObjectLayout::RustInstance) => {
                let ri = unsafe {
                    v.as_object()
                        .cast::<bex2_heap_types::RustInstanceObject>()
                        .as_ref()
                };
                Some(*ri.class())
            }
            _ => None,
        }
    }

    /// Reads runtime type argument `index` of an `InstanceObject`, or `None` if layout/bounds mismatch.
    #[must_use]
    pub fn instance_type_arg(v: Value, index: usize) -> Option<Value> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Instance) {
            return None;
        }
        let inst = unsafe { v.as_object().cast::<InstanceObject>().as_ref() };
        let cls = unsafe { inst.class().as_ref() };
        let type_args = *cls.type_args() as usize;
        if index >= type_args {
            return None;
        }
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(v)) };
        Some(unsafe { (*slots.add(index)).get_relaxed() })
    }

    /// Reads field `index` of an `InstanceObject`, or `None` if layout/bounds mismatch.
    #[must_use]
    pub fn instance_field(v: Value, index: usize) -> Option<Value> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Instance) {
            return None;
        }
        let inst = unsafe { v.as_object().cast::<InstanceObject>().as_ref() };
        let cls = unsafe { inst.class().as_ref() };
        let field_count = *cls.field_count() as usize;
        if index >= field_count {
            return None;
        }
        let type_args = *cls.type_args() as usize;
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(v)) };
        Some(unsafe { (*slots.add(type_args + index)).get_relaxed() })
    }

    /// Writes `val` to field `index` of an `InstanceObject` using the atomic
    /// `SharedValue` store + GC card-table write barrier. Returns `false` if
    /// `obj` is not an `InstanceObject` or `index` is out of bounds.
    pub fn instance_field_set(&mut self, obj: Value, index: usize, val: Value) -> bool {
        if unsafe { value_layout(obj) } != Some(ObjectLayout::Instance) {
            return false;
        }
        let inst = unsafe { obj.as_object().cast::<InstanceObject>().as_ref() };
        let cls = unsafe { inst.class().as_ref() };
        let field_count = *cls.field_count() as usize;
        if index >= field_count {
            return false;
        }
        let type_args = *cls.type_args() as usize;
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(obj)) };
        let no_gc = self.os.no_gc();
        unsafe {
            self.os
                .heap()
                .store_slot(no_gc, &*slots.add(type_args + index), val);
        }
        true
    }

    /// Returns the reified element [`TypeRef`] of an `ArrayObject`.
    #[must_use]
    pub fn list_elem_type(v: Value) -> Option<TypeRef> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Array) {
            return None;
        }
        let arr = unsafe { v.as_object().cast::<ArrayObject>().as_ref() };
        Some(arr.ty)
    }

    /// Sets element `index` of `ArrayObject` `arr` atomically with card-table
    /// write barrier. Returns `Err(len)` if `index >= len`.
    pub fn list_set(&mut self, arr: Value, index: usize, val: Value) -> Result<(), usize> {
        let Ok(idx_i64) = i64::try_from(index) else {
            return Err(Self::list_len(arr).unwrap_or(0));
        };
        unsafe { bex2_runtime::ops::array_try_set(self.os, arr, idx_i64, val) }
    }

    /// Appends `val` to `ArrayObject` `arr` and returns the new length.
    pub fn list_push(&mut self, arr: Value, val: Value) -> Option<usize> {
        if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
            return None;
        }
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
        Some(unsafe { bex2_runtime::ops::array_push(self.os, arr, val) } as usize)
    }

    /// Inserts `val` at `index` (`0..=len`) of `ArrayObject` `arr`. Returns
    /// `Ok(new_len)` or `Err(cur_len)` if out of bounds.
    pub fn list_insert(&mut self, arr: Value, index: usize, val: Value) -> Result<usize, usize> {
        if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
            return Err(0);
        }
        let Ok(idx_i64) = i64::try_from(index) else {
            return Err(Self::list_len(arr).unwrap_or(0));
        };
        unsafe { bex2_runtime::ops::array_try_insert(self.os, arr, val, idx_i64) }
    }

    /// Atomically pops the last element of `ArrayObject` `arr`.
    /// Returns `None` if `arr` is not an array, `Some(None)` if empty, or `Some(Some(val))`.
    pub fn list_pop(&mut self, arr: Value) -> Option<Option<Value>> {
        if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
            return None;
        }
        Some(unsafe { bex2_runtime::ops::array_try_pop(self.os, arr) })
    }

    /// Atomically removes element `index` of `ArrayObject` `arr`.
    /// Returns `Ok(removed)` or `Err(len)` if out of bounds.
    pub fn list_remove(&mut self, arr: Value, index: usize) -> Result<Value, usize> {
        if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
            return Err(0);
        }
        let Ok(idx_i64) = i64::try_from(index) else {
            return Err(Self::list_len(arr).unwrap_or(0));
        };
        unsafe { bex2_runtime::ops::array_try_remove_at(self.os, arr, idx_i64) }
    }

    /// Clears all elements of `ArrayObject` `arr`.
    pub fn list_clear(&mut self, arr: Value) -> bool {
        if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
            return false;
        }
        unsafe { bex2_runtime::ops::array_clear(self.os, arr) };
        true
    }

    /// Copies a `[start, end)` slice of `ArrayObject` `arr` (clamped to `len`).
    ///
    /// The length and backing-storage snapshot is atomic, while each element in
    /// `[start, end)` is read wait-free/separately and may reflect concurrent
    /// writes to individual indices.
    #[must_use]
    pub fn list_slice_values(arr: Value, start: usize, end: usize) -> Option<Vec<Value>> {
        if unsafe { value_layout(arr) } != Some(ObjectLayout::Array) {
            return None;
        }
        let arr_ptr =
            core::ptr::from_ref(&*unsafe { arr.as_object().cast::<ArrayObject>().as_ref() });
        let (len, storage) = unsafe { snapshot_array_len_and_storage(arr_ptr) };
        let s = start.min(len);
        let e = end.min(len).max(s);
        let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
        let mut out = Vec::with_capacity(e - s);
        for i in s..e {
            out.push(unsafe { (*data.add(i)).get_relaxed() });
        }
        Some(out)
    }

    /// Returns the reified `(key_type, value_type)` of a `MapObject`.
    #[must_use]
    pub fn map_types(v: Value) -> Option<(TypeRef, TypeRef)> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Map) {
            return None;
        }
        let m = unsafe { v.as_object().cast::<MapObject>().as_ref() };
        Some((m.key_ty, m.value_ty))
    }

    /// Returns the current entry count of a `MapObject`.
    #[must_use]
    pub fn map_len(v: Value) -> Option<usize> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Map) {
            return None;
        }
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
        Some(unsafe { bex2_runtime::ops::map_len(v) } as usize)
    }

    /// Returns whether `map` contains `key` (single atomic seqlock lookup).
    pub fn map_has(&mut self, map: Value, key: Value) -> Result<bool, String> {
        unsafe { bex2_runtime::ops::map_get_opt(self.os, map, key) }.map(|opt| opt.is_some())
    }

    /// Atomic map lookup distinguishing absent (`Ok(None)`) from present `null`
    /// (`Ok(Some(Value::NULL))`).
    pub fn map_get_opt(&mut self, map: Value, key: Value) -> Result<Option<Value>, String> {
        unsafe { bex2_runtime::ops::map_get_opt(self.os, map, key) }
    }

    /// Inserts or updates `(key, val)` in `MapObject` `map`.
    ///
    /// Returns `false` if `map` is not a `MapObject` or if the runtime rejects
    /// the insertion (e.g. an unhashable key or custom hook requirement), in
    /// which case a pending exception is left on the worker.
    pub fn map_set(&mut self, map: Value, key: Value, val: Value) -> bool {
        if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
            return false;
        }
        unsafe { bex2_runtime::ops::map_set(self.os, map, key, val) };
        !self.os.has_exception()
    }

    /// Atomically removes `key` from `MapObject` `map`, returning `Ok(None)` if
    /// absent or `Ok(Some(old_val))` if present.
    pub fn map_remove_opt(&mut self, map: Value, key: Value) -> Result<Option<Value>, String> {
        unsafe { bex2_runtime::ops::map_try_remove(self.os, map, key) }
    }

    /// Clears all entries of `MapObject` `map`.
    pub fn map_clear(&mut self, map: Value) -> bool {
        if unsafe { value_layout(map) } != Some(ObjectLayout::Map) {
            return false;
        }
        unsafe { bex2_runtime::ops::map_clear(self.os, map) };
        true
    }

    /// Returns the byte length of a `BytesObject`.
    #[must_use]
    pub fn bytes_len(v: Value) -> Option<usize> {
        let slice = unsafe { bex2_runtime::ops::read_bytes_slice(v) }?;
        Some(slice.len())
    }

    /// Copies bytes from `BytesObject` starting at `offset` into `dst`.
    /// Returns `Ok(bytes_read)` or `Err(total_len)` if `offset > total_len`.
    pub fn bytes_read_at(v: Value, offset: usize, dst: &mut [u8]) -> Result<usize, usize> {
        let slice = unsafe { bex2_runtime::ops::read_bytes_slice(v) }.ok_or(0usize)?;
        let len = slice.len();
        if offset > len {
            return Err(len);
        }
        let avail = (len - offset).min(dst.len());
        for (out_b, cell) in dst[..avail].iter_mut().zip(&slice[offset..offset + avail]) {
            *out_b = cell.load(Ordering::Acquire);
        }
        Ok(avail)
    }

    /// CoW-safe write of `src` into `BytesObject` at `offset`.
    /// Returns `Err(total_len)` if `offset + src.len() > total_len`.
    pub fn bytes_write_at(&mut self, v: Value, offset: usize, src: &[u8]) -> Result<(), usize> {
        unsafe { bex2_runtime::ops::bytes_write_at(self.os, v, offset, src) }
    }

    /// Returns the UTF-8 byte length of a `String`, `SmallString`, or `StringSlice`.
    #[must_use]
    pub fn string_len(v: Value) -> Option<usize> {
        unsafe { bex2_runtime::ops::read_string_bytes(v) }.map(<[u8]>::len)
    }

    /// Copies the UTF-8 bytes of a `String`, `SmallString`, or `StringSlice`.
    #[must_use]
    pub fn string_read_utf8(v: Value) -> Option<Vec<u8>> {
        unsafe { bex2_runtime::ops::read_string_bytes(v) }.map(<[u8]>::to_vec)
    }

    /// Returns the reified per-slot element [`TypeRef`]s of a `TupleObject`.
    #[must_use]
    pub fn tuple_elem_types(v: Value) -> Option<Vec<TypeRef>> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Tuple) {
            return None;
        }
        let tup = unsafe { v.as_object().cast::<TupleObject>().as_ref() };
        let len = *tup.len() as usize;
        let data = unsafe { tuple_data_ptr(value_as_raw_ptr(v)) };
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            out.push(unsafe { (*data.add(i)).ty });
        }
        Some(out)
    }

    /// Requests cancellation of a `FutureObject` value. Returns `None` if `v`
    /// is not a `FutureObject`, or `Some(cancelled)`.
    pub fn cancel_future(&mut self, v: Value) -> Option<bool> {
        let fut = bex2_scheduler::value_as_future(v)?;
        let sched = bex2_scheduler::Scheduler::from_worker(self.os)?;
        Some(unsafe { sched.cancel_future(fut) })
    }

    /// Compiled-style trampoline that awaits `args[0]` (a `FutureObject`) on a
    /// `BexTaskStack` via `bex2_scheduler::task_await_future`.
    pub unsafe extern "C" fn await_future_trampoline(
        worker: *mut std::ffi::c_void,
        args: *const Value,
        arg_count: usize,
        out: *mut Value,
        _type_args: *const Value,
        _type_arg_count: usize,
    ) {
        if arg_count == 0 || args.is_null() {
            return;
        }
        let future = unsafe { *args };
        let (_new_worker, res) =
            unsafe { bex2_scheduler::task_await_future(worker.cast::<OSWorker>(), future, false) };
        if !out.is_null() {
            unsafe { *out = res };
        }
    }

    /// Reads the length of a BAML list (`ArrayObject`).
    #[must_use]
    pub fn list_len(v: Value) -> Option<usize> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Array) {
            return None;
        }
        let arr = core::ptr::from_ref(&*unsafe { v.as_object().cast::<ArrayObject>().as_ref() });
        let (len, _) = unsafe { snapshot_array_len_and_storage(arr) };
        Some(len)
    }

    /// Reads element `index` of a BAML list (`ArrayObject`).
    #[must_use]
    pub fn list_get(v: Value, index: usize) -> Option<Value> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Array) {
            return None;
        }
        let arr = core::ptr::from_ref(&*unsafe { v.as_object().cast::<ArrayObject>().as_ref() });
        let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
        if index >= len {
            return None;
        }
        let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
        Some(unsafe { (*data.add(index)).get_relaxed() })
    }

    /// Snapshots an `ArrayObject`'s length and backing storage **once** and
    /// invokes `f(index, item)` for each element in `0..len` without repeating
    /// layout checks or atomic storage loads per element.
    ///
    /// Returns `None` if `v` is not an `ArrayObject`, otherwise `Some(Ok(len))`
    /// or `Some(Err(e))` on the first callback error.
    ///
    /// # Safety
    /// The backing storage pointer is held live across every invocation of `f`.
    /// `f` must not allocate on the BAML heap, trigger a GC collection or
    /// safepoint, or otherwise relocate or mutate `v`'s backing storage.
    pub unsafe fn for_each_list_item<E>(
        v: Value,
        mut f: impl FnMut(usize, Value) -> Result<(), E>,
    ) -> Option<Result<usize, E>> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Array) {
            return None;
        }
        let arr = core::ptr::from_ref(&*unsafe { v.as_object().cast::<ArrayObject>().as_ref() });
        let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
        let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
        for i in 0..len {
            let item = unsafe { (*data.add(i)).get_relaxed() };
            if let Err(e) = f(i, item) {
                return Some(Err(e));
            }
        }
        Some(Ok(len))
    }

    /// Snapshots all `(key, value)` entries of a BAML map (`MapObject`).
    #[must_use]
    pub fn map_entries(&mut self, v: Value) -> Option<Vec<(Value, Value)>> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Map) {
            return None;
        }
        self.with_root_scope(|scope| {
            let r_map = scope.push(v);
            let mut raw = Vec::new();
            let mut spins: u32 = 0;
            loop {
                let map = core::ptr::from_ref(&*unsafe {
                    scope.get(r_map).as_object().cast::<MapObject>().as_ref()
                });
                if unsafe { MapObject::try_snapshot(map, &mut raw) } {
                    break;
                }
                spins = spins.wrapping_add(1);
                if spins < 16 {
                    std::hint::spin_loop();
                } else {
                    scope.worker().os.poll_safepoint();
                    std::thread::yield_now();
                    spins = 0;
                }
            }
            Some(raw.into_iter().map(|(k, v, _)| (k, v)).collect())
        })
    }

    /// Reads the length of a BAML tuple (`TupleObject`).
    #[must_use]
    pub fn tuple_len(v: Value) -> Option<usize> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Tuple) {
            return None;
        }
        let tup = unsafe { v.as_object().cast::<TupleObject>().as_ref() };
        Some(*tup.len() as usize)
    }

    /// Reads element `index` of a BAML tuple (`TupleObject`).
    #[must_use]
    pub fn tuple_get(v: Value, index: usize) -> Option<Value> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Tuple) {
            return None;
        }
        let tup = unsafe { v.as_object().cast::<TupleObject>().as_ref() };
        if index >= *tup.len() as usize {
            return None;
        }
        let data = unsafe { tuple_data_ptr(value_as_raw_ptr(v)) };
        Some(unsafe { (*data.add(index)).value })
    }

    /// Reads the carried slot type of element `index` of a BAML tuple (`TupleObject`).
    #[must_use]
    pub fn tuple_slot_type(v: Value, index: usize) -> Option<ThinPtr<TypeObject>> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::Tuple) {
            return None;
        }
        let tup = unsafe { v.as_object().cast::<TupleObject>().as_ref() };
        if index >= *tup.len() as usize {
            return None;
        }
        let data = unsafe { tuple_data_ptr(value_as_raw_ptr(v)) };
        Some(unsafe { (*data.add(index)).ty })
    }

    /// Reads the variant index of an `EnumVariantObject`.
    #[must_use]
    pub fn enum_variant(v: Value) -> Option<u32> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::EnumVariant) {
            return None;
        }
        let ev = unsafe { v.as_object().cast::<EnumVariantObject>().as_ref() };
        Some(ev.index)
    }

    /// Borrows the UTF-8 contents of a string value until the next allocation.
    #[must_use]
    pub fn str(&self, v: Value) -> Option<&str> {
        unsafe { bex2_runtime::ops::read_string_bytes(v) }
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
    }

    /// Copies the bytes of a `uint8array` (`BytesObject`) value.
    #[must_use]
    pub fn bytes(&self, v: Value) -> Option<Vec<u8>> {
        let slice = unsafe { bex2_runtime::ops::read_bytes_slice(v) }?;
        Some(slice.iter().map(|b| b.load(Ordering::Acquire)).collect())
    }

    /// Reads a `BigIntObject` as `(is_negative, little_endian_unsigned_magnitude)`.
    #[must_use]
    pub fn bigint_le(v: Value) -> Option<(bool, Vec<u8>)> {
        if unsafe { value_layout(v) } != Some(ObjectLayout::BigInt) {
            return None;
        }
        let bi = unsafe { v.as_object().cast::<BigIntObject>().as_ref() };
        Some(twos_complement_limbs_to_magnitude_le(bi.limbs()))
    }

    /// Extracts a typed `Arc<T>` payload from a `RustInstanceObject` (type-id
    /// verified via BEP-092's `RustPayloadVTable`).
    #[must_use]
    pub fn rust_payload<T: Send + Sync + 'static>(v: Value) -> Option<Arc<T>> {
        extract_rust_handle_arc::<T>(v)
    }

    /// Resolves a callable BAML value (`Closure`, `BoundMethod`, `RawFunction`,
    /// or `RealizedFunction`) into `(trampoline_entry, optional_first_arg)`.
    #[must_use]
    pub fn callable_entry(v: Value) -> Option<(TrampolineFn, Option<Value>)> {
        match unsafe { value_layout(v) } {
            Some(ObjectLayout::Closure) => {
                let clo = unsafe { v.as_object().cast::<ClosureObject>().as_ref() };
                let entry: TrampolineFn =
                    unsafe { std::mem::transmute(clo.entry().as_ptr().as_ptr()) };
                Some((entry, Some(v)))
            }
            Some(ObjectLayout::BoundMethod) => {
                let bm = unsafe { v.as_object().cast::<BoundMethodObject>().as_ref() };
                let entry: TrampolineFn =
                    unsafe { std::mem::transmute(bm.entry().as_ptr().as_ptr()) };
                Some((entry, Some(*bm.receiver())))
            }
            Some(ObjectLayout::RawFunction) => {
                let rf = unsafe { v.as_object().cast::<RawFunctionObject>().as_ref() };
                let entry: TrampolineFn =
                    unsafe { std::mem::transmute(rf.entry.as_ptr().as_ptr()) };
                Some((entry, None))
            }
            Some(ObjectLayout::RealizedFunction) => {
                let rf = unsafe { v.as_object().cast::<RealizedFunctionObject>().as_ref() };
                let entry: TrampolineFn =
                    unsafe { std::mem::transmute(rf.entry().as_ptr().as_ptr()) };
                Some((entry, None))
            }
            _ => None,
        }
    }

    /// Returns the bound type arguments of a `RealizedFunction` or `BoundMethod`
    /// (empty for `Closure`, `RawFunction`, or non-callables).
    #[must_use]
    pub fn callable_type_args(v: Value) -> Vec<Value> {
        match unsafe { value_layout(v) } {
            Some(ObjectLayout::RealizedFunction) => {
                let rf = unsafe { v.as_object().cast::<RealizedFunctionObject>().as_ref() };
                rf.type_args()
                    .iter()
                    .copied()
                    .map(Self::type_value)
                    .collect()
            }
            Some(ObjectLayout::BoundMethod) => {
                let bm = unsafe { v.as_object().cast::<BoundMethodObject>().as_ref() };
                bm.type_args()
                    .iter()
                    .copied()
                    .map(Self::type_value)
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    // ========================================================================
    // Exceptions & diagnostics
    // ========================================================================

    /// Raises `v` as an exception with a fresh `baml.errors.Context`.
    pub fn raise(&mut self, v: Value) {
        self.os.raise_exception(v);
    }

    /// Raises a typed `baml.panics.*` runtime panic on this worker.
    pub fn throw_panic(&mut self, panic: RtPanic<'_>) {
        self.os.throw_panic(panic);
    }

    #[inline]
    #[must_use]
    pub fn has_exception(&self) -> bool {
        self.os.has_exception()
    }

    #[inline]
    pub fn take_exception(&mut self) -> Option<(Value, Value)> {
        self.os.take_exception()
    }

    #[inline]
    #[must_use]
    pub fn well_known_class(&self, kind: WellKnownClass) -> Option<ClassRef> {
        self.os.ext.runtime.well_known_class(kind)
    }

    /// Formats `v` to a human-readable string (using `baml.ToString` / runtime
    /// display formatting). May allocate.
    pub fn format(&mut self, v: Value) -> Option<String> {
        unsafe { bex2_runtime::ops::format_value_to_string(self.os, v) }
    }
}

/// Converts `(negative, little_endian_unsigned_magnitude)` into two's-complement
/// `u64` limbs matching `BigIntObject::limbs()`.
fn magnitude_le_to_twos_complement_limbs(negative: bool, le_magnitude: &[u8]) -> Vec<u64> {
    let trimmed_len = le_magnitude
        .iter()
        .rposition(|&b| b != 0)
        .map_or(0, |i| i + 1);
    if trimmed_len == 0 {
        return vec![0];
    }
    let mag = &le_magnitude[..trimmed_len];
    let n_limbs = trimmed_len.div_ceil(8);
    let mut limbs = vec![0u64; n_limbs];
    for (i, &byte) in mag.iter().enumerate() {
        limbs[i / 8] |= u64::from(byte) << ((i % 8) * 8);
    }
    if !negative {
        // Positive two's complement needs a 0 high limb if MSB is 1.
        if (limbs[n_limbs - 1] & (1u64 << 63)) != 0 {
            limbs.push(0);
        }
        return limbs;
    }
    // Negate: bitwise invert + 1.
    let mut carry = 1u64;
    for limb in &mut limbs {
        let (v, ovf) = (!*limb).overflowing_add(carry);
        *limb = v;
        carry = u64::from(ovf);
    }
    // Ensure sign bit is 1 for negative numbers.
    if (limbs[limbs.len() - 1] & (1u64 << 63)) == 0 {
        limbs.push(u64::MAX);
    }
    limbs
}

/// Converts two's-complement `u64` limbs into `(is_negative, trimmed_le_magnitude)`.
fn twos_complement_limbs_to_magnitude_le(limbs: &[u64]) -> (bool, Vec<u8>) {
    if limbs.is_empty() {
        return (false, Vec::new());
    }
    let negative = (limbs[limbs.len() - 1] & (1u64 << 63)) != 0;
    let mut mag_limbs = limbs.to_vec();
    if negative {
        let mut carry = 1u64;
        for limb in &mut mag_limbs {
            let (v, ovf) = (!*limb).overflowing_add(carry);
            *limb = v;
            carry = u64::from(ovf);
        }
    }
    let mut bytes = Vec::with_capacity(mag_limbs.len() * 8);
    for limb in mag_limbs {
        bytes.extend_from_slice(&limb.to_le_bytes());
    }
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    (negative && !bytes.is_empty(), bytes)
}

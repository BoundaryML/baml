//! Native BEP-092 C-ABI implementations for BAML stdlib namespaces (`baml.*`).
//!
//! All functions in this module are exported under their exact BEP-092 mangled
//! symbol names (`__baml_rust_F_...` / `__baml_rust_M_...`) and invoked directly
//! by Cranelift-compiled code via:
//! - Bare scalar C ABI (`f64`/`i64` registers) for pure scalar math/bit ops
//! - Marshaled sync C ABI `(worker: *mut OSWorker, argv: *const Value, out: *mut Value)`
//! - Direct-poll async C ABI `(worker: *mut OSWorker, argv: *const Value) -> *mut c_void`
//!
//! Zero Tokio dependency: `baml.ws` lives in `bex2_io::ws`.

use std::{
    any::Any as StdAny,
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    task::{Context, Waker},
};

use baml_heap2_types::{
    ArrayObject, ArrayStorageObject, ClassObject, InstanceObject, MapEntriesObject, MapObject,
    RustInstanceObject, ThinPtr, Value, tag,
};
use bex2_heap::OSWorker;
use num_bigint::BigInt;

use crate::{
    native_abi::{
        NATIVE_ASYNC_DONE, NATIVE_ASYNC_THREW, NATIVE_ASYNC_WAIT, baml_native_rt_async_start,
        baml_native_rt_enter_native, baml_native_rt_exit_native, lookup_class, lookup_enum,
    },
    ops::{alloc_num_bigint, bigint_to_num, map_set, read_bytes_slice, read_str},
};

pub mod archive;
pub mod crypto;
pub mod csv;
pub mod glob;
pub mod math;
pub mod path;
pub mod random;
pub mod regex;
pub mod sap;
pub mod string;
pub mod time;
pub mod toml;
pub mod yaml;

// ============================================================================
// Argument Reading & Output Writing
// ============================================================================

#[inline]
pub(crate) unsafe fn arg(argv: *const Value, idx: usize) -> Value {
    if argv.is_null() {
        Value::NULL
    } else {
        unsafe { *argv.add(idx) }
    }
}

#[inline]
pub(crate) unsafe fn write_out(out: *mut Value, val: Value) {
    if !out.is_null() {
        unsafe { *out = val };
    }
}

#[inline]
pub(crate) unsafe fn read_str_owned(val: Value) -> String {
    unsafe { read_str(val) }.unwrap_or("").to_owned()
}

#[inline]
pub(crate) unsafe fn read_str_opt(val: Value) -> Option<String> {
    if val.type_id() == tag::NULL {
        None
    } else {
        Some(unsafe { read_str_owned(val) })
    }
}

#[inline]
pub(crate) unsafe fn read_bytes_vec(val: Value) -> Vec<u8> {
    unsafe { read_bytes_slice(val) }.unwrap_or(&[]).to_vec()
}

#[inline]
pub(crate) const fn read_int(val: Value) -> i64 {
    val.raw_payload().cast_signed()
}

#[inline]
pub(crate) const fn read_int_opt(val: Value) -> Option<i64> {
    if val.type_id() == tag::INT {
        Some(read_int(val))
    } else {
        None
    }
}

#[inline]
pub(crate) const fn read_float(val: Value) -> f64 {
    f64::from_bits(val.raw_payload())
}

#[inline]
pub(crate) const fn read_bool(val: Value) -> bool {
    val.raw_payload() != 0
}

#[inline]
pub(crate) const fn read_bool_opt(val: Value) -> Option<bool> {
    if val.type_id() == tag::BOOL {
        Some(read_bool(val))
    } else {
        None
    }
}

/// Reads a `baml` `bigint` (`tag::BIGINT`) into a `num_bigint::BigInt`.
pub(crate) unsafe fn read_bigint(val: Value) -> BigInt {
    unsafe { bigint_to_num(val) }
}

/// Allocates a `baml` `bigint` (`tag::BIGINT`) from a `num_bigint::BigInt`.
pub(crate) fn alloc_bigint(w: &mut OSWorker, v: &BigInt) -> Value {
    alloc_num_bigint(w, v)
}

/// Reads a `string[]` (`tag::ARRAY`) into a `Vec<String>`.
pub(crate) unsafe fn read_string_array(val: Value) -> Vec<String> {
    let vals = unsafe { read_value_array(val) };
    vals.into_iter()
        .map(|v| unsafe { read_str_owned(v) })
        .collect()
}

/// Reads an `int[]` (`tag::ARRAY`) into a `Vec<i64>`.
pub(crate) unsafe fn read_int_array(val: Value) -> Vec<i64> {
    let vals = unsafe { read_value_array(val) };
    vals.into_iter().map(read_int).collect()
}

/// Snapshots all elements of a `tag::ARRAY` into a `Vec<Value>`.
pub(crate) unsafe fn read_value_array(val: Value) -> Vec<Value> {
    if val.type_id() != tag::ARRAY || val.as_ptr_unchecked().is_null() {
        return Vec::new();
    }
    let arr = val.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, storage) = unsafe { bex2_scheduler::snapshot_array_len_and_storage(arr) };
    let Some(st) = storage else {
        return Vec::new();
    };
    if len == 0 {
        return Vec::new();
    }
    let data = unsafe { ArrayStorageObject::data_ptr_raw(st.addr().as_ptr().cast::<u8>()) };
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        out.push(unsafe { (*data.add(i)).get_relaxed() });
    }
    out
}

/// Snapshots all live `(key, val)` pairs from a `tag::MAP` in insertion order.
pub(crate) unsafe fn read_value_map(val: Value) -> Vec<(Value, Value)> {
    if val.type_id() != tag::MAP || val.as_ptr_unchecked().is_null() {
        return Vec::new();
    }
    let map = val.as_ptr_unchecked().cast::<MapObject>();
    let Some(entries_ptr) = (unsafe { (*map).entries }) else {
        return Vec::new();
    };
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
    let used = (unsafe { (*map).used } as usize).min(cap);
    if used == 0 {
        return Vec::new();
    }
    let records = unsafe { MapEntriesObject::records_ptr_raw(entries_raw) };
    let hashes = unsafe { MapEntriesObject::hashes_ptr_raw(entries_raw, cap) };
    let mut out = Vec::with_capacity(unsafe { (*map).len } as usize);
    for i in 0..used {
        let h = unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
        if h != 0 {
            let rec = unsafe { &*records.add(i) };
            out.push((rec.key.get_relaxed(), rec.value.get_relaxed()));
        }
    }
    out
}

// ============================================================================
// GC-Safe Container, Instance, Enum & `rust class` Allocation
// ============================================================================

/// Allocates a `tag::ARRAY` containing `elems` (safely rooting all elements).
pub(crate) fn alloc_value_array(w: &mut OSWorker, elems: &[Value]) -> Value {
    let len = elems.len();
    let mark = w.root_mark();
    let mut roots = Vec::with_capacity(len);
    for &v in elems {
        roots.push(w.push_root(v));
    }
    let arr_val = w.alloc_array(len, None);
    if len > 0 {
        let arr_obj = arr_val.as_ptr_unchecked().cast::<ArrayObject>();
        if let Some(st_ptr) = unsafe { (*arr_obj).ptr } {
            let dst =
                unsafe { ArrayStorageObject::data_ptr_raw(st_ptr.addr().as_ptr().cast::<u8>()) };
            for (i, &r_idx) in roots.iter().enumerate() {
                let v = w.get_root(r_idx);
                unsafe { (*dst.add(i)).store_pub(v) };
            }
            unsafe { (*arr_obj).len = len as u64 };
        }
    }
    w.pop_roots_to(mark);
    arr_val
}

/// Allocates a `string[]` from a slice of Rust strings.
pub(crate) fn alloc_string_array<S: AsRef<str>>(w: &mut OSWorker, items: &[S]) -> Value {
    let mark = w.root_mark();
    let mut roots = Vec::with_capacity(items.len());
    for s in items {
        let sv = w.alloc_string(s.as_ref());
        roots.push(w.push_root(sv));
    }
    let arr_val = w.alloc_array(items.len(), None);
    if !items.is_empty() {
        let arr_obj = arr_val.as_ptr_unchecked().cast::<ArrayObject>();
        if let Some(st_ptr) = unsafe { (*arr_obj).ptr } {
            let dst =
                unsafe { ArrayStorageObject::data_ptr_raw(st_ptr.addr().as_ptr().cast::<u8>()) };
            for (i, &r_idx) in roots.iter().enumerate() {
                let v = w.get_root(r_idx);
                unsafe { (*dst.add(i)).store_pub(v) };
            }
            unsafe { (*arr_obj).len = items.len() as u64 };
        }
    }
    w.pop_roots_to(mark);
    arr_val
}

/// Allocates an `int[]` from a slice of `i64` values.
pub(crate) fn alloc_int_array(w: &mut OSWorker, items: &[i64]) -> Value {
    let arr_val = w.alloc_array(items.len(), None);
    if !items.is_empty() {
        let arr_obj = arr_val.as_ptr_unchecked().cast::<ArrayObject>();
        if let Some(st_ptr) = unsafe { (*arr_obj).ptr } {
            let dst =
                unsafe { ArrayStorageObject::data_ptr_raw(st_ptr.addr().as_ptr().cast::<u8>()) };
            for (i, &n) in items.iter().enumerate() {
                unsafe { (*dst.add(i)).store_pub(Value::int(n)) };
            }
            unsafe { (*arr_obj).len = items.len() as u64 };
        }
    }
    arr_val
}

/// Allocates a `tag::MAP` from `(key, val)` pairs (unique keys, preserving order, GC-safe).
pub(crate) fn alloc_value_map(w: &mut OSWorker, pairs: &[(Value, Value)]) -> Value {
    let len = pairs.len();
    let mark = w.root_mark();
    let mut k_roots = Vec::with_capacity(len);
    let mut v_roots = Vec::with_capacity(len);
    for &(k, v) in pairs {
        k_roots.push(w.push_root(k));
        v_roots.push(w.push_root(v));
    }
    let map_val = w.alloc_map(len, None, None);
    let r_map = w.push_root(map_val);
    for i in 0..len {
        let cur_map = w.get_root(r_map);
        let k = w.get_root(k_roots[i]);
        let v = w.get_root(v_roots[i]);
        unsafe { map_set(w, cur_map, k, v) };
    }
    let out = w.get_root(r_map);
    w.pop_roots_to(mark);
    out
}

/// Allocates a `map<string, V>` from `(String, Value)` pairs (GC-safe).
pub(crate) fn alloc_string_keyed_map(w: &mut OSWorker, pairs: Vec<(String, Value)>) -> Value {
    let mark = w.root_mark();
    let mut v_roots = Vec::with_capacity(pairs.len());
    let mut keys = Vec::with_capacity(pairs.len());
    for (k, v) in pairs {
        keys.push(k);
        v_roots.push(w.push_root(v));
    }
    let mut kv_roots = Vec::with_capacity(keys.len());
    for (i, k) in keys.into_iter().enumerate() {
        let kv = w.alloc_string(&k);
        let kr = w.push_root(kv);
        kv_roots.push((kr, v_roots[i]));
    }
    let raw_pairs: Vec<(Value, Value)> = kv_roots
        .into_iter()
        .map(|(kr, vr)| (w.get_root(kr), w.get_root(vr)))
        .collect();
    let map_val = alloc_value_map(w, &raw_pairs);
    w.pop_roots_to(mark);
    map_val
}

/// Allocates a `baml` package class instance by dotted name (e.g. `"regex.Match"`,
/// `"errors.ParseError"`), safely rooting all `fields` across allocation.
pub(crate) fn alloc_baml_instance(w: &mut OSWorker, dotted_name: &str, fields: &[Value]) -> Value {
    let Some(cls) = lookup_class("baml", dotted_name) else {
        panic!("baml stdlib class `baml.{dotted_name}` not found in class registry");
    };
    let mark = w.root_mark();
    let mut roots = Vec::with_capacity(fields.len());
    for &f in fields {
        roots.push(w.push_root(f));
    }
    let inst_val = unsafe { w.alloc_instance(cls) };
    let raw = inst_val.as_ptr_unchecked();
    let slots = unsafe { InstanceObject::slots_ptr_raw(raw) };
    let cls_ref = unsafe { cls.as_ref() };
    let base = usize::from(*cls_ref.type_args());
    let total = cls_ref.slot_count();
    for (i, &r_idx) in roots.iter().enumerate() {
        if base + i < total {
            let v = w.get_root(r_idx);
            unsafe { (*slots.add(base + i)).store_pub(v) };
        }
    }
    w.pop_roots_to(mark);
    inst_val
}

/// Returns a static `baml` enum variant by dotted name (e.g. `"ops.Ordering"`, `"regex.ErrorKind"`).
pub(crate) fn alloc_baml_enum(dotted_name: &str, discriminant: i64) -> Value {
    let Some(en) = lookup_enum("baml", dotted_name) else {
        panic!("baml stdlib enum `baml.{dotted_name}` not found in enum registry");
    };
    let variants = unsafe { en.as_ref().variants() };
    if let Ok(idx) = usize::try_from(discriminant)
        && idx < variants.len()
    {
        return Value::from_ptr(
            tag::ENUM_VARIANT,
            variants[idx].addr().as_ptr().cast::<u8>(),
        );
    }
    Value::NULL
}

type ErasedArc = Arc<dyn StdAny + Send + Sync>;

unsafe extern "C" fn drop_boxed_erased_arc(data: *mut c_void) {
    if !data.is_null() {
        unsafe { drop(Box::from_raw(data.cast::<ErasedArc>())) };
    }
}

/// Allocates a `baml` `rust class` handle wrapping `Arc::new(value)` in a [`RustInstanceObject`].
pub(crate) fn alloc_baml_rust_class<T: Send + Sync + 'static>(
    w: &mut OSWorker,
    dotted_name: &str,
    value: T,
) -> Value {
    let erased: ErasedArc = Arc::new(value);
    let raw_ptr = Box::into_raw(Box::new(erased)).cast::<c_void>();
    let cls = lookup_class("baml", dotted_name);
    unsafe { w.alloc_rust_instance(cls, raw_ptr, Some(drop_boxed_erased_arc), &[]) }
}

/// Extracts a cloned `Arc<T>` from a `rust class` [`RustInstanceObject`] (safe across GC).
pub(crate) unsafe fn read_baml_rust_class<T: Send + Sync + 'static>(val: Value) -> Option<Arc<T>> {
    if val.type_id() == tag::RUST_INSTANCE && !val.as_ptr_unchecked().is_null() {
        let raw = val.as_ptr_unchecked();
        let inst =
            unsafe { ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
        let data = unsafe { inst.as_ref().payload().data };
        if !data.is_null() {
            let arc_ref = unsafe { &*data.cast::<ErasedArc>() };
            return Arc::clone(arc_ref).downcast::<T>().ok();
        }
    }
    None
}

/// Reads field `field_idx` (after generic slots) of an `InstanceObject`.
pub(crate) unsafe fn read_instance_field(val: Value, field_idx: usize) -> Value {
    if val.type_id() != tag::INSTANCE || val.as_ptr_unchecked().is_null() {
        return Value::NULL;
    }
    let raw = val.as_ptr_unchecked();
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let inst_ref = unsafe { inst.as_ref() };
    let type_args = usize::from(*inst_ref.type_args());
    let total = type_args + usize::from(*inst_ref.fields());
    let slot = type_args + field_idx;
    if slot < total {
        let slots = unsafe { InstanceObject::slots_ptr_raw(raw) };
        unsafe { (*slots.add(slot)).get_relaxed() }
    } else {
        Value::NULL
    }
}

/// Reads a field of an `InstanceObject` by its declared BAML field name.
pub(crate) unsafe fn read_instance_field_by_name(val: Value, name: &str) -> Option<Value> {
    if val.type_id() != tag::INSTANCE || val.as_ptr_unchecked().is_null() {
        return None;
    }
    let raw = val.as_ptr_unchecked();
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let inst_ref = unsafe { inst.as_ref() };
    let cls_ref = unsafe { inst_ref.class().as_ref() };
    let type_args = usize::from(*cls_ref.type_args());
    let slots = unsafe { InstanceObject::slots_ptr_raw(raw) };
    for (i, field) in cls_ref.fields().iter().enumerate() {
        if &*field.name == name {
            return Some(unsafe { (*slots.add(type_args + i)).get_relaxed() });
        }
    }
    None
}

/// Returns the `ClassObject` thin pointer of an `InstanceObject` or `RustInstanceObject`.
pub(crate) unsafe fn instance_class_ptr(val: Value) -> Option<ThinPtr<ClassObject>> {
    if val.as_ptr_unchecked().is_null() {
        return None;
    }
    match val.type_id() {
        tag::INSTANCE => {
            let raw = val.as_ptr_unchecked();
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            Some(unsafe { *inst.as_ref().class() })
        }
        tag::RUST_INSTANCE => {
            let raw = val.as_ptr_unchecked();
            let inst = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let inst_ref = unsafe { inst.as_ref() };
            if inst_ref.type_tag().raw() == 0 {
                None
            } else {
                Some(*inst_ref.class())
            }
        }
        _ => None,
    }
}

// ============================================================================
// Error & Panic Throwing Helpers
// ============================================================================

/// Throws a single-message `baml` error class (e.g. `"errors.ParseError"`,
/// `"errors.InvalidArgument"`, `"errors.Io"`, `"errors.LlmClient"`,
/// `"toml.ParseError"`, `"yaml.ParseError"`).
pub(crate) fn throw_baml_error(w: &mut OSWorker, error_dotted_name: &str, message: &str) {
    let msg_val = w.alloc_string(message);
    let err_val = alloc_baml_instance(w, error_dotted_name, &[msg_val]);
    w.set_exception(err_val);
}

/// Throws a multi-field `baml` error class (e.g. `"crypto.DecryptionFailure"`,
/// `"regex.Error"`, `"csv.Error"`).
pub(crate) fn throw_baml_instance(w: &mut OSWorker, dotted_name: &str, fields: &[Value]) {
    let err_val = alloc_baml_instance(w, dotted_name, fields);
    w.set_exception(err_val);
}

/// Raises a runtime panic (`Value::with_panic()` set so wildcard `catch` skips it).
pub(crate) fn throw_baml_panic(w: &mut OSWorker, message: &str) {
    let val = w.alloc_string(message).with_panic();
    w.set_exception(val);
}

// ============================================================================
// Zero-Tokio Direct-Poll Async Helpers (`//rust:async` in `bex2_runtime`)
// ============================================================================

struct ReadyAsyncState<F> {
    produce: Option<F>,
}

unsafe extern "C" fn drop_boxed<T>(ptr: *mut c_void) {
    if !ptr.is_null() {
        unsafe { drop(Box::from_raw(ptr.cast::<T>())) };
    }
}

/// Creates a `NativeAsyncOp` that completes immediately on the first poll
/// by invoking `produce(worker) -> Result<Value, ()>` (where `Err(())` means
/// `produce` already called `w.set_exception(...)`). Zero thread spawning, zero Tokio!
pub(crate) unsafe fn start_ready_async<F>(worker: *mut OSWorker, produce: F) -> *mut c_void
where
    F: FnOnce(&mut OSWorker) -> Result<Value, ()> + Send + 'static,
{
    unsafe extern "C" fn poll_fn<F>(
        state_ptr: *mut c_void,
        _waker_cx: *mut c_void,
        worker: *mut OSWorker,
        out: *mut Value,
    ) -> u64
    where
        F: FnOnce(&mut OSWorker) -> Result<Value, ()> + Send + 'static,
    {
        let state = unsafe { &mut *state_ptr.cast::<ReadyAsyncState<F>>() };
        let w = unsafe { &mut *worker };
        let Some(produce) = state.produce.take() else {
            return NATIVE_ASYNC_DONE;
        };
        match produce(w) {
            Ok(val) => {
                unsafe { write_out(out, val) };
                NATIVE_ASYNC_DONE
            }
            Err(()) => {
                unsafe { write_out(out, Value::NULL) };
                NATIVE_ASYNC_THREW
            }
        }
    }

    let state = Box::new(ReadyAsyncState {
        produce: Some(produce),
    });
    unsafe {
        baml_native_rt_async_start(
            worker,
            Box::into_raw(state).cast::<c_void>(),
            poll_fn::<F>,
            drop_boxed::<ReadyAsyncState<F>>,
        )
    }
}

struct BlockingShared<R> {
    done: AtomicBool,
    result: Mutex<Option<R>>,
    waker: Mutex<Option<Waker>>,
}

struct BlockingAsyncState<R, F, M> {
    work: Option<F>,
    materialize: Option<M>,
    shared: Arc<BlockingShared<R>>,
    started: bool,
}

/// Runs a blocking Rust closure `work` on a background OS thread (`std::thread::spawn`),
/// waking the `BexTask` via `Waker::wake()` on completion and running `materialize`
/// on the `OSWorker` thread to allocate BAML `Value`s or throw errors. Zero Tokio!
pub(crate) unsafe fn start_blocking_async<R, F, M>(
    worker: *mut OSWorker,
    work: F,
    materialize: M,
) -> *mut c_void
where
    R: Send + 'static,
    F: FnOnce() -> R + Send + 'static,
    M: FnOnce(&mut OSWorker, R) -> Result<Value, ()> + Send + 'static,
{
    unsafe extern "C" fn poll_fn<R, F, M>(
        state_ptr: *mut c_void,
        waker_cx: *mut c_void,
        worker: *mut OSWorker,
        out: *mut Value,
    ) -> u64
    where
        R: Send + 'static,
        F: FnOnce() -> R + Send + 'static,
        M: FnOnce(&mut OSWorker, R) -> Result<Value, ()> + Send + 'static,
    {
        let state = unsafe { &mut *state_ptr.cast::<BlockingAsyncState<R, F, M>>() };
        let cx = unsafe { &mut *waker_cx.cast::<Context<'_>>() };

        if state.shared.done.load(Ordering::Acquire) {
            let res = state
                .shared
                .result
                .lock()
                .ok()
                .and_then(|mut g| g.take())
                .expect("blocking async result missing after done");
            let mat = state
                .materialize
                .take()
                .expect("materialize already consumed");
            let w = unsafe { &mut *worker };
            return match mat(w, res) {
                Ok(val) => {
                    unsafe { write_out(out, val) };
                    NATIVE_ASYNC_DONE
                }
                Err(()) => {
                    unsafe { write_out(out, Value::NULL) };
                    NATIVE_ASYNC_THREW
                }
            };
        }

        // Register waker BEFORE starting thread or re-checking `done` (prevents lost wakeup).
        if let Ok(mut wg) = state.shared.waker.lock() {
            *wg = Some(cx.waker().clone());
        }

        if !state.started {
            state.started = true;
            if let Some(work) = state.work.take() {
                let shared = Arc::clone(&state.shared);
                unsafe { baml_native_rt_enter_native(worker) };
                std::thread::spawn(move || {
                    let res = work();
                    if let Ok(mut rg) = shared.result.lock() {
                        *rg = Some(res);
                    }
                    shared.done.store(true, Ordering::Release);
                    if let Some(waker) = shared.waker.lock().ok().and_then(|mut g| g.take()) {
                        waker.wake();
                    }
                });
                unsafe { baml_native_rt_exit_native(worker) };
            }
        }

        // Re-check `done` in case the background thread finished before waker registration.
        if state.shared.done.load(Ordering::Acquire) {
            let res = state
                .shared
                .result
                .lock()
                .ok()
                .and_then(|mut g| g.take())
                .expect("blocking async result missing after done");
            let mat = state
                .materialize
                .take()
                .expect("materialize already consumed");
            let w = unsafe { &mut *worker };
            return match mat(w, res) {
                Ok(val) => {
                    unsafe { write_out(out, val) };
                    NATIVE_ASYNC_DONE
                }
                Err(()) => {
                    unsafe { write_out(out, Value::NULL) };
                    NATIVE_ASYNC_THREW
                }
            };
        }

        NATIVE_ASYNC_WAIT
    }

    let state = Box::new(BlockingAsyncState::<R, F, M> {
        work: Some(work),
        materialize: Some(materialize),
        shared: Arc::new(BlockingShared::<R> {
            done: AtomicBool::new(false),
            result: Mutex::new(None),
            waker: Mutex::new(None),
        }),
        started: false,
    });
    unsafe {
        baml_native_rt_async_start(
            worker,
            Box::into_raw(state).cast::<c_void>(),
            poll_fn::<R, F, M>,
            drop_boxed::<BlockingAsyncState<R, F, M>>,
        )
    }
}

// ============================================================================
// Core Container / Bytes Encoding Helpers (Uint8Array hex/base64, Map._entry_at)
// ============================================================================

/// `baml.Uint8Array.to_hex(self) -> string`
#[unsafe(export_name = "__baml_rust_M_4_baml_0_10_Uint8Array_7_to_uhex")]
pub unsafe extern "C" fn baml_uint8array_to_hex(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let w = unsafe { &mut *worker };
    let bytes = unsafe { read_bytes_vec(arg(argv, 0)) };
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    let val = w.alloc_string(&s);
    unsafe { write_out(out, val) };
}

/// `baml.Uint8Array.from_hex(hex: string) -> uint8array throws baml.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_4_baml_0_10_Uint8Array_9_from_uhex")]
pub unsafe extern "C" fn baml_uint8array_from_hex(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let s = unsafe { read_str_owned(arg(argv, 0)) };
    let raw = s.as_bytes();
    if !raw.len().is_multiple_of(2) {
        throw_baml_error(
            w,
            "errors.InvalidArgument",
            "from_hex: odd-length hex string",
        );
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    let mut bytes = Vec::with_capacity(raw.len() / 2);
    for pair in raw.as_chunks::<2>().0 {
        let hi = match pair[0] {
            b'0'..=b'9' => pair[0] - b'0',
            b'a'..=b'f' => pair[0] - b'a' + 10,
            b'A'..=b'F' => pair[0] - b'A' + 10,
            _ => {
                throw_baml_error(
                    w,
                    "errors.InvalidArgument",
                    "from_hex: invalid hex character",
                );
                unsafe { write_out(out, Value::NULL) };
                return;
            }
        };
        let lo = match pair[1] {
            b'0'..=b'9' => pair[1] - b'0',
            b'a'..=b'f' => pair[1] - b'a' + 10,
            b'A'..=b'F' => pair[1] - b'A' + 10,
            _ => {
                throw_baml_error(
                    w,
                    "errors.InvalidArgument",
                    "from_hex: invalid hex character",
                );
                unsafe { write_out(out, Value::NULL) };
                return;
            }
        };
        bytes.push((hi << 4) | lo);
    }
    let val = w.alloc_bytes(&bytes);
    unsafe { write_out(out, val) };
}

/// `baml.Uint8Array.to_base64(self) -> string`
#[unsafe(export_name = "__baml_rust_M_4_baml_0_10_Uint8Array_10_to_ubase64")]
pub unsafe extern "C" fn baml_uint8array_to_base64(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let w = unsafe { &mut *worker };
    let bytes = unsafe { read_bytes_vec(arg(argv, 0)) };
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        s.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        s.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        s.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        s.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    let val = w.alloc_string(&s);
    unsafe { write_out(out, val) };
}

/// `baml.Uint8Array.from_base64(base64: string) -> uint8array throws baml.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_4_baml_0_10_Uint8Array_12_from_ubase64")]
pub unsafe extern "C" fn baml_uint8array_from_base64(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let s = unsafe { read_str_owned(arg(argv, 0)) };
    let trimmed = s.trim_end_matches('=');
    let mut vals = Vec::with_capacity(trimmed.len());
    for b in trimmed.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => {
                throw_baml_error(
                    w,
                    "errors.InvalidArgument",
                    "from_base64: invalid base64 character",
                );
                unsafe { write_out(out, Value::NULL) };
                return;
            }
        };
        vals.push(v);
    }
    if vals.len() % 4 == 1 {
        throw_baml_error(
            w,
            "errors.InvalidArgument",
            "from_base64: invalid base64 length",
        );
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    let mut bytes = Vec::with_capacity((vals.len() * 3) / 4);
    for chunk in vals.chunks(4) {
        let v0 = chunk[0];
        let v1 = chunk[1];
        bytes.push((v0 << 2) | (v1 >> 4));
        if chunk.len() >= 3 {
            let v2 = chunk[2];
            bytes.push(((v1 & 0x0f) << 4) | (v2 >> 2));
            if chunk.len() == 4 {
                let v3 = chunk[3];
                bytes.push(((v2 & 0x03) << 6) | v3);
            }
        }
    }
    let val = w.alloc_bytes(&bytes);
    unsafe { write_out(out, val) };
}

/// `baml.Map._entry_at(self, index: int) -> (K, V)?`
#[unsafe(export_name = "__baml_rust_M_4_baml_0_3_Map_11__uentry_uat")]
pub unsafe extern "C" fn baml_map_entry_at(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let map_val = unsafe { arg(argv, 0) };
    let idx = read_int(unsafe { arg(argv, 1) });
    if map_val.type_id() != tag::MAP || idx < 0 {
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    let target = usize::try_from(idx).unwrap_or(usize::MAX);
    let obj = map_val.as_ptr_unchecked().cast::<MapObject>();
    let Some(entries_ptr) = (unsafe { (*obj).entries }) else {
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let entries_raw = entries_ptr.addr().as_ptr().cast::<u8>();
    #[allow(clippy::cast_possible_truncation)]
    let cap = unsafe { *entries_ptr.as_ref().capacity() } as usize;
    let limit = (unsafe { (*obj).used } as usize).min(cap);
    let records = unsafe { MapEntriesObject::records_ptr_raw(entries_raw) };
    let hashes = unsafe { MapEntriesObject::hashes_ptr_raw(entries_raw, cap) };
    let mut seen = 0usize;
    for i in 0..limit {
        let h = unsafe { (&*hashes.add(i).cast::<AtomicU32>()).load(Ordering::Acquire) };
        if h != 0 {
            if seen == target {
                let rec = unsafe { &*records.add(i) };
                let k = rec.key.get_relaxed();
                let v = rec.value.get_relaxed();
                let mark = w.root_mark();
                let rk = w.push_root(k);
                let rv = w.push_root(v);
                let pair = [w.get_root(rk), w.get_root(rv)];
                let tup = w.alloc_tuple(&pair);
                w.pop_roots_to(mark);
                unsafe { write_out(out, tup) };
                return;
            }
            seen += 1;
        }
    }
    unsafe { write_out(out, Value::NULL) };
}

/// `baml.Map._entries(self) -> unknown[]` (flat `[key0, value0, key1, value1, ...]`)
#[unsafe(export_name = "__baml_rust_M_4_baml_0_3_Map_9__uentries")]
pub unsafe extern "C" fn baml_map_entries(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let map_val = unsafe { arg(argv, 0) };
    let arr = unsafe { crate::ops::map_entries(w, map_val) };
    unsafe { write_out(out, arr) };
}

/// `baml.sys.argv() -> string[] throws never`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sys_4_argv")]
pub unsafe extern "C" fn baml_sys_argv(
    worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    unsafe { crate::ops::baml_rt_argv(worker, out) };
}

/// `baml.json.parse(s: string) -> json throws baml.json.ParseError`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_json_5_parse")]
pub unsafe extern "C" fn baml_json_parse(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let (sh, sp) = unsafe { arg(argv, 0) }.to_parts();
    unsafe { crate::json::baml_rt_json_parse(worker, sh, sp, std::ptr::null(), out) };
}

/// `baml.Bigint.to_int(self) -> int throws baml.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_4_baml_0_6_Bigint_7_to_uint")]
pub unsafe extern "C" fn baml_bigint_to_int(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let v = unsafe { read_bigint(arg(argv, 0)) };
    if let Ok(n) = i64::try_from(&v) {
        unsafe { write_out(out, Value::int(n)) };
    } else {
        throw_baml_error(
            w,
            "errors.InvalidArgument",
            "Bigint.to_int: value out of int range",
        );
        unsafe { write_out(out, Value::NULL) };
    }
}

/// `reflect.Type._to_string_impl(self) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_18__uto_ustring_uimpl")]
pub unsafe extern "C" fn reflect_type_to_string_impl(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let (vh, vp) = unsafe { arg(argv, 0) }.to_parts();
    unsafe { crate::ops::baml_rt_value_to_string(worker, vh, vp, out) };
}

// ============================================================================
// Zero-Tokio BEP-092 `//rust:async` Entrypoints (`baml.env.*`, `baml.io.*`)
// ============================================================================

/// `baml.env.get(key: string) -> string? throws baml.errors.Io | baml.errors.ParseError`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_env_3_get")]
pub unsafe extern "C" fn baml_env_get(w: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let key = unsafe { read_str_owned(arg(argv, 0)) };
    unsafe {
        start_ready_async(w, move |w| match std::env::var(&key) {
            Ok(v) => Ok(w.alloc_string(&v)),
            Err(std::env::VarError::NotPresent) => Ok(Value::NULL),
            Err(std::env::VarError::NotUnicode(_)) => {
                throw_baml_error(
                    w,
                    "errors.ParseError",
                    &format!("environment variable '{key}' is not valid UTF-8"),
                );
                Err(())
            }
        })
    }
}

/// `baml.io.print(s: string) -> null throws never`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_io_5_print")]
pub unsafe extern "C" fn baml_io_print(w: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let s = unsafe { read_str_owned(arg(argv, 0)) };
    unsafe {
        start_ready_async(w, move |_w| {
            use std::io::Write as _;
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(s.as_bytes());
            let _ = out.flush();
            Ok(Value::NULL)
        })
    }
}

/// `baml.io.eprint(s: string) -> null throws never`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_io_6_eprint")]
pub unsafe extern "C" fn baml_io_eprint(w: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let s = unsafe { read_str_owned(arg(argv, 0)) };
    unsafe {
        start_ready_async(w, move |_w| {
            use std::io::Write as _;
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(s.as_bytes());
            let _ = err.flush();
            Ok(Value::NULL)
        })
    }
}

/// `baml.io.input(prompt: string?) -> string throws baml.errors.Io`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_io_5_input")]
pub unsafe extern "C" fn baml_io_input(w: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let prompt = unsafe { read_str_opt(arg(argv, 0)) };
    unsafe {
        start_blocking_async(
            w,
            move || -> Result<String, String> {
                use std::io::Write as _;
                if let Some(p) = prompt {
                    let mut out = std::io::stdout().lock();
                    out.write_all(p.as_bytes())
                        .and_then(|()| out.flush())
                        .map_err(|e| format!("Failed to write prompt to stdout: {e}"))?;
                }
                let mut line = String::new();
                std::io::stdin()
                    .read_line(&mut line)
                    .map_err(|e| format!("Failed to read line from stdin: {e}"))?;
                if line.ends_with('\n') {
                    line.pop();
                    if line.ends_with('\r') {
                        line.pop();
                    }
                }
                Ok(line)
            },
            |w, res| match res {
                Ok(line) => Ok(w.alloc_string(&line)),
                Err(msg) => {
                    throw_baml_error(w, "errors.Io", &msg);
                    Err(())
                }
            },
        )
    }
}

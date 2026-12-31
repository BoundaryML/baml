//! Native no-op telemetry builtins (`trace.*`) and pass-through wire
//! sanitization builtins (`ai.internal.{_sanitize_text, _sanitize_request_header}`).
//!
//! Native AOT executables do not currently run the telemetry collector pipeline;
//! these shims preserve type-safe neutral values so BAML programs and stdlib
//! packages touching `trace` or `ai.wire` compile, link, and execute cleanly
//! across both Cranelift and WebAssembly targets.

use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use baml_type::RealizedTy;
use bex2_abi::{OSWorker, enum_variant_to_value, value_as_raw_ptr, value_layout, write_out};
use bex2_heap_types::{
    EnumVariantObject, LangPackage, ObjectLayout, RustInstanceData, RustInstanceObject, ThinPtr,
    TypeHead, TypeObject, Value, arc_payload_vtable, arc_payload_vtable_eq,
};

use crate::{
    ops::{map_set, read_str, snapshot_map_entries_rooted},
    reflect::{alloc_instance_with_fields, arg_at, program_of, throw_user_panic},
    thread_stack::on_thread_stack,
};

static NEXT_SPAN_ID: AtomicU64 = AtomicU64::new(1);

/// Opaque payload backing `trace.SpanId`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct NoopSpanId {
    id: u64,
}

/// Owned metadata entry value stored inside detached `NoopOptions`.
#[derive(Debug, Clone)]
enum MetaVal {
    String(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Null,
}

/// Detached tracing options payload backing `trace.Options`.
#[derive(Debug, Clone, Default)]
struct NoopOptions {
    /// Variant index into `trace.Mode` (`Hidden=0`, `Timing=1`, `Span=2`).
    mode: Option<usize>,
    inputs: Option<bool>,
    output: Option<bool>,
    error: Option<bool>,
    distinct_id: Option<String>,
    /// Shallow metadata patch in insertion order (`Null` records key removal).
    metadata: Vec<(String, MetaVal)>,
}

fn value_to_meta(val: Value) -> MetaVal {
    if val.is_null() {
        return MetaVal::Null;
    }
    if let Some(b) = val.as_boolean() {
        return MetaVal::Bool(b);
    }
    if let Some(i) = val.as_int() {
        return MetaVal::Int(i);
    }
    if let Some(f) = val.as_float() {
        return MetaVal::Float(f);
    }
    if let Some(s) = unsafe { read_str(val) } {
        return MetaVal::String(s.to_owned());
    }
    MetaVal::Null
}

fn meta_to_value(w: &mut OSWorker, v: &MetaVal) -> Value {
    match v {
        MetaVal::String(s) => w.alloc_string_val(s),
        MetaVal::Int(i) => Value::int(*i),
        MetaVal::Float(f) => Value::float(*f),
        MetaVal::Bool(b) => Value::boolean(*b),
        MetaVal::Null => Value::NULL,
    }
}

fn merge_metadata_arg(w: &mut OSWorker, dst: &mut Vec<(String, MetaVal)>, map_val: Value) {
    if map_val.is_null() || unsafe { value_layout(map_val) } != Some(ObjectLayout::Map) {
        return;
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map_val);
    let entries = unsafe { snapshot_map_entries_rooted(w, r_map) };
    for (k, v, _) in entries {
        if let Some(ks) = unsafe { read_str(k) } {
            let mv = value_to_meta(v);
            if let Some(slot) = dst.iter_mut().find(|(existing, _)| existing == ks) {
                slot.1 = mv;
            } else {
                dst.push((ks.to_owned(), mv));
            }
        }
    }
    w.pop_roots_to(mark);
}

/// Payload backing `trace.ReservedSpan`.
#[derive(Debug, Clone)]
struct NoopReservedSpan {
    id: u64,
    options: NoopOptions,
}

/// Payload backing `trace.Span`.
#[derive(Debug)]
struct NoopSpan {
    closed: AtomicBool,
}

fn alloc_trace_rust_instance<T: Send + Sync + 'static>(
    w: &mut OSWorker,
    class_name: &str,
    payload: T,
) -> Value {
    let Some(cls) =
        program_of(w).and_then(|p| p.find_lang_class(LangPackage::Trace, "", class_name))
    else {
        throw_user_panic(
            w,
            &format!("trace.{class_name} class missing from static metadata"),
        );
        return Value::NULL;
    };
    let raw_ptr = Arc::into_raw(Arc::new(payload)).cast_mut().cast::<c_void>();
    let vtable = arc_payload_vtable::<T>();
    let data = unsafe { RustInstanceData::new(raw_ptr, Some(vtable)) };
    let inst = unsafe { w.alloc_rust_instance(cls, data, &[]) };
    unsafe { bex2_heap::rust_instance_to_value(inst) }
}

fn alloc_trace_rust_instance_eq<T: PartialEq + core::hash::Hash + Send + Sync + 'static>(
    w: &mut OSWorker,
    class_name: &str,
    payload: T,
) -> Value {
    let Some(cls) =
        program_of(w).and_then(|p| p.find_lang_class(LangPackage::Trace, "", class_name))
    else {
        throw_user_panic(
            w,
            &format!("trace.{class_name} class missing from static metadata"),
        );
        return Value::NULL;
    };
    let raw_ptr = Arc::into_raw(Arc::new(payload)).cast_mut().cast::<c_void>();
    let vtable = arc_payload_vtable_eq::<T>();
    let data = unsafe { RustInstanceData::new(raw_ptr, Some(vtable)) };
    let inst = unsafe { w.alloc_rust_instance(cls, data, &[]) };
    unsafe { bex2_heap::rust_instance_to_value(inst) }
}

fn read_rust_payload<'a, T: Send + Sync + 'static>(val: Value) -> Option<&'a T> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::RustInstance) {
        return None;
    }
    let raw = value_as_raw_ptr(val);
    let nn = NonNull::new(raw.cast::<()>())?;
    let ri = unsafe { ThinPtr::<RustInstanceObject>::from_addr(nn) };
    let payload = unsafe { ri.as_ref().payload() };
    let vtable = payload.vtable()?;
    let expected = arc_payload_vtable::<T>();
    if !std::ptr::eq(vtable, expected) && (vtable.type_id)() != std::any::TypeId::of::<T>() {
        return None;
    }
    let data = payload.data();
    if data.is_null() {
        return None;
    }
    Some(unsafe { &*data.cast::<T>() })
}

fn read_mode_arg(val: Value) -> Option<usize> {
    if val.is_null() {
        return None;
    }
    if unsafe { value_layout(val) } != Some(ObjectLayout::EnumVariant) {
        return None;
    }
    let ev = unsafe { &*value_as_raw_ptr(val).cast::<EnumVariantObject>() };
    Some(ev.index as usize)
}

fn mode_value(w: &OSWorker, mode: Option<usize>) -> Value {
    let Some(idx) = mode else {
        return Value::NULL;
    };
    let Some(enm) = program_of(w).and_then(|p| p.find_lang_enum(LangPackage::Trace, "", "Mode"))
    else {
        return Value::NULL;
    };
    let variants = unsafe { enm.as_ref().variants() };
    let Some(&vptr) = variants.get(idx) else {
        return Value::NULL;
    };
    unsafe { enum_variant_to_value(vptr) }
}

fn alloc_empty_metadata_map(w: &mut OSWorker, include_null: bool) -> Value {
    let str_ty = w.sentinels().string_type;
    let mut members: Vec<RealizedTy<TypeHead>> = vec![
        RealizedTy::String,
        RealizedTy::Int,
        RealizedTy::Float,
        RealizedTy::Bool,
    ];
    if include_null {
        members.push(RealizedTy::Null);
    }
    let val_ty: ThinPtr<TypeObject> =
        w.alloc_type(None, RealizedTy::Union(members.into_boxed_slice()));
    w.alloc_map_val(0, str_ty, val_ty)
}

fn alloc_settings_val(w: &mut OSWorker, opts: &NoopOptions) -> Value {
    let mark = w.root_mark();
    let Some(prog) = program_of(w) else {
        throw_user_panic(w, "trace.Settings: static program not initialized");
        return Value::NULL;
    };
    let Some(capture_cls) = prog.find_lang_class(LangPackage::Trace, "", "Capture") else {
        throw_user_panic(w, "trace.Capture class missing from static metadata");
        return Value::NULL;
    };
    let Some(ctx_opts_cls) = prog.find_lang_class(LangPackage::Trace, "", "ContextOptions") else {
        throw_user_panic(w, "trace.ContextOptions class missing from static metadata");
        return Value::NULL;
    };
    let Some(settings_cls) = prog.find_lang_class(LangPackage::Trace, "", "Settings") else {
        throw_user_panic(w, "trace.Settings class missing from static metadata");
        return Value::NULL;
    };

    let inputs_val = opts.inputs.map_or(Value::NULL, Value::boolean);
    let output_val = opts.output.map_or(Value::NULL, Value::boolean);
    let error_val = opts.error.map_or(Value::NULL, Value::boolean);
    let capture_val =
        alloc_instance_with_fields(w, capture_cls, &[], &[inputs_val, output_val, error_val]);
    let r_capture = w.push_root(capture_val);

    let distinct_val = match opts.distinct_id.as_deref() {
        Some(s) => w.alloc_string_val(s),
        None => Value::NULL,
    };
    let r_distinct = w.push_root(distinct_val);

    let meta_val = alloc_empty_metadata_map(w, true);
    let r_meta = w.push_root(meta_val);
    for (k, v) in &opts.metadata {
        let iter_mark = w.root_mark();
        let kv = w.alloc_string_val(k);
        let r_k = w.push_root(kv);
        let vv = meta_to_value(w, v);
        let r_v = w.push_root(vv);
        unsafe { map_set(w, w.get_root(r_meta), w.get_root(r_k), w.get_root(r_v)) };
        w.pop_roots_to(iter_mark);
    }

    let ctx_opts_val = alloc_instance_with_fields(
        w,
        ctx_opts_cls,
        &[],
        &[w.get_root(r_distinct), w.get_root(r_meta)],
    );
    let r_ctx_opts = w.push_root(ctx_opts_val);

    let mode_val = mode_value(w, opts.mode);
    let settings_val = alloc_instance_with_fields(
        w,
        settings_cls,
        &[],
        &[mode_val, w.get_root(r_capture), w.get_root(r_ctx_opts)],
    );
    w.pop_roots_to(mark);
    settings_val
}

// ============================================================================
// `trace.Options` methods (5)
// ============================================================================

/// `trace.Options._context(self, metadata, distinct_id) -> Options throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_7_Options_9__ucontext")]
pub unsafe extern "C" fn trace_options_context(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
    let r_meta = w.push_root(unsafe { arg_at(argv, 1) });
    let r_distinct = w.push_root(unsafe { arg_at(argv, 2) });
    let mut opts = read_rust_payload::<NoopOptions>(unsafe { arg_at(argv, 0) })
        .cloned()
        .unwrap_or_default();
    merge_metadata_arg(w, &mut opts.metadata, w.get_root(r_meta));
    if let Some(s) = unsafe { read_str(w.get_root(r_distinct)) } {
        opts.distinct_id = Some(s.to_owned());
    }
    let val = alloc_trace_rust_instance(w, "Options", opts);
    w.pop_roots_to(mark);
    unsafe { write_out(out, val) };
}

/// `trace.Options.mode(self, mode: Mode?) -> Options throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_7_Options_4_mode")]
pub unsafe extern "C" fn trace_options_mode(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mut opts = read_rust_payload::<NoopOptions>(unsafe { arg_at(argv, 0) })
        .cloned()
        .unwrap_or_default();
    opts.mode = read_mode_arg(unsafe { arg_at(argv, 1) });
    let val = alloc_trace_rust_instance(w, "Options", opts);
    unsafe { write_out(out, val) };
}

/// `trace.Options._span(self, inputs: bool?, output: bool?, error: bool?) -> Options throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_7_Options_6__uspan")]
pub unsafe extern "C" fn trace_options_span(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mut opts = read_rust_payload::<NoopOptions>(unsafe { arg_at(argv, 0) })
        .cloned()
        .unwrap_or_default();
    opts.mode = Some(2); // Mode.Span
    opts.inputs = unsafe { arg_at(argv, 1) }.as_boolean();
    opts.output = unsafe { arg_at(argv, 2) }.as_boolean();
    opts.error = unsafe { arg_at(argv, 3) }.as_boolean();
    let val = alloc_trace_rust_instance(w, "Options", opts);
    unsafe { write_out(out, val) };
}

/// `trace.Options.inspect(self) -> Settings throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_7_Options_7_inspect")]
#[on_thread_stack]
pub unsafe extern "C" fn trace_options_inspect(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let opts = read_rust_payload::<NoopOptions>(unsafe { arg_at(argv, 0) })
        .cloned()
        .unwrap_or_default();
    let val = alloc_settings_val(w, &opts);
    unsafe { write_out(out, val) };
}

/// `trace.Options.reserve(self) -> ReservedSpan throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_7_Options_7_reserve")]
pub unsafe extern "C" fn trace_options_reserve(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mut opts = read_rust_payload::<NoopOptions>(unsafe { arg_at(argv, 0) })
        .cloned()
        .unwrap_or_default();
    opts.mode = Some(2); // Mode.Span
    let id = NEXT_SPAN_ID.fetch_add(1, Ordering::Relaxed);
    let val = alloc_trace_rust_instance(w, "ReservedSpan", NoopReservedSpan { id, options: opts });
    unsafe { write_out(out, val) };
}

// ============================================================================
// `trace.ReservedSpan` methods (2)
// ============================================================================

/// `trace.ReservedSpan.id(self) -> SpanId throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_12_ReservedSpan_2_id")]
pub unsafe extern "C" fn trace_reserved_span_id(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let id = read_rust_payload::<NoopReservedSpan>(unsafe { arg_at(argv, 0) })
        .map_or_else(|| NEXT_SPAN_ID.fetch_add(1, Ordering::Relaxed), |r| r.id);
    let val = alloc_trace_rust_instance_eq(w, "SpanId", NoopSpanId { id });
    unsafe { write_out(out, val) };
}

/// `trace.ReservedSpan.inspect(self) -> Settings throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_12_ReservedSpan_7_inspect")]
#[on_thread_stack]
pub unsafe extern "C" fn trace_reserved_span_inspect(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let opts = read_rust_payload::<NoopReservedSpan>(unsafe { arg_at(argv, 0) })
        .map(|r| r.options.clone())
        .unwrap_or_default();
    let val = alloc_settings_val(w, &opts);
    unsafe { write_out(out, val) };
}

// ============================================================================
// `trace` free functions (8)
// ============================================================================

/// `trace._options(mode: Mode?) -> Options throws never`
#[unsafe(export_name = "__baml_rust_F_5_trace_0_9__uoptions")]
pub unsafe extern "C" fn trace_options(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let w = unsafe { &mut *worker };
    let opts = NoopOptions {
        mode: read_mode_arg(unsafe { arg_at(argv, 0) }),
        ..NoopOptions::default()
    };
    let val = alloc_trace_rust_instance(w, "Options", opts);
    unsafe { write_out(out, val) };
}

/// `trace._span(inputs: bool?, output: bool?, error: bool?) -> Options throws never`
#[unsafe(export_name = "__baml_rust_F_5_trace_0_6__uspan")]
pub unsafe extern "C" fn trace_span(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let w = unsafe { &mut *worker };
    let opts = NoopOptions {
        mode: Some(2), // Mode.Span
        inputs: unsafe { arg_at(argv, 0) }.as_boolean(),
        output: unsafe { arg_at(argv, 1) }.as_boolean(),
        error: unsafe { arg_at(argv, 2) }.as_boolean(),
        ..NoopOptions::default()
    };
    let val = alloc_trace_rust_instance(w, "Options", opts);
    unsafe { write_out(out, val) };
}

/// `trace.current_span_id() -> SpanId? throws never`
#[unsafe(export_name = "__baml_rust_F_5_trace_0_17_current_uspan_uid")]
pub unsafe extern "C" fn trace_current_span_id(
    _worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
}

/// `trace._context(metadata, distinct_id) -> Options throws never`
#[unsafe(export_name = "__baml_rust_F_5_trace_0_9__ucontext")]
pub unsafe extern "C" fn trace_context(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
    let r_meta = w.push_root(unsafe { arg_at(argv, 0) });
    let r_distinct = w.push_root(unsafe { arg_at(argv, 1) });
    let mut opts = NoopOptions {
        distinct_id: unsafe { read_str(w.get_root(r_distinct)) }.map(str::to_owned),
        ..NoopOptions::default()
    };
    merge_metadata_arg(w, &mut opts.metadata, w.get_root(r_meta));
    let val = alloc_trace_rust_instance(w, "Options", opts);
    w.pop_roots_to(mark);
    unsafe { write_out(out, val) };
}

/// `trace.current_context() -> Context throws never`
#[unsafe(export_name = "__baml_rust_F_5_trace_0_16_current_ucontext")]
pub unsafe extern "C" fn trace_current_context(
    worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let Some(cls) =
        program_of(w).and_then(|p| p.find_lang_class(LangPackage::Trace, "", "Context"))
    else {
        throw_user_panic(w, "trace.Context class missing from static metadata");
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let mark = w.root_mark();
    let meta = alloc_empty_metadata_map(w, false);
    let r_meta = w.push_root(meta);
    let ctx_val = alloc_instance_with_fields(w, cls, &[], &[Value::NULL, w.get_root(r_meta)]);
    w.pop_roots_to(mark);
    unsafe { write_out(out, ctx_val) };
}

/// `trace._start_span(target, inputs, parent, metadata, distinct_id) -> Span throws SpanError`
#[unsafe(export_name = "__baml_rust_F_5_trace_0_13__ustart_uspan")]
pub unsafe extern "C" fn trace_start_span(
    worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = alloc_trace_rust_instance(
        w,
        "Span",
        NoopSpan {
            closed: AtomicBool::new(false),
        },
    );
    unsafe { write_out(out, val) };
}

/// `trace._passthrough() -> Options | ReservedSpan throws never`
#[unsafe(export_name = "__baml_rust_F_5_trace_0_13__upassthrough")]
pub unsafe extern "C" fn trace_passthrough(
    worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = alloc_trace_rust_instance(w, "Options", NoopOptions::default());
    unsafe { write_out(out, val) };
}

/// `trace._create_span(target, inputs, config) -> Span throws SpanError`
#[unsafe(export_name = "__baml_rust_F_5_trace_0_14__ucreate_uspan")]
pub unsafe extern "C" fn trace_create_span(
    worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = alloc_trace_rust_instance(
        w,
        "Span",
        NoopSpan {
            closed: AtomicBool::new(false),
        },
    );
    unsafe { write_out(out, val) };
}

// ============================================================================
// `trace.Span` methods (7)
// ============================================================================

/// `trace.Span.id(self) -> SpanId? throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_4_Span_2_id")]
pub unsafe extern "C" fn trace_span_id(
    _worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
}

/// `trace.Span.is_closed(self) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_4_Span_10_is_uclosed")]
pub unsafe extern "C" fn trace_span_is_closed(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let closed = read_rust_payload::<NoopSpan>(unsafe { arg_at(argv, 0) })
        .is_some_and(|s| s.closed.load(Ordering::Relaxed));
    unsafe { write_out(out, Value::boolean(closed)) };
}

fn close_span_arg(argv: *const Value) {
    if let Some(span) = read_rust_payload::<NoopSpan>(unsafe { arg_at(argv, 0) }) {
        span.closed.store(true, Ordering::Relaxed);
    }
}

/// `trace.Span.finish<T>(self, value: T) -> void throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_4_Span_6_finish")]
pub unsafe extern "C" fn trace_span_finish(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    close_span_arg(argv);
    unsafe { write_out(out, Value::NULL) };
}

/// `trace.Span.fail<E>(self, error: E) -> void throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_4_Span_4_fail")]
pub unsafe extern "C" fn trace_span_fail(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    close_span_arg(argv);
    unsafe { write_out(out, Value::NULL) };
}

/// `trace.Span.fail_with_context<E>(self, error: E, context: baml.errors.Context) -> void throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_4_Span_19_fail_uwith_ucontext")]
pub unsafe extern "C" fn trace_span_fail_with_context(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    close_span_arg(argv);
    unsafe { write_out(out, Value::NULL) };
}

/// `trace.Span.close(self) -> void throws never`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_4_Span_5_close")]
pub unsafe extern "C" fn trace_span_close(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    close_span_arg(argv);
    unsafe { write_out(out, Value::NULL) };
}

/// `trace.Span._activate(self) -> void throws SpanError`
#[unsafe(export_name = "__baml_rust_M_5_trace_0_4_Span_10__uactivate")]
pub unsafe extern "C" fn trace_span_activate(
    _worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
}

// ============================================================================
// `ai.internal` wire credential sanitization (2) — matches `btel_settings::network`
// with `Scrub::Log` (zero extra deps, 100% wasm32-compatible).
// ============================================================================

const REDACTED: &str = "REDACTED";

const CREDENTIAL_WORDS: &[&str] = &[
    "auth",
    "authentication",
    "authorization",
    "key",
    "keyid",
    "apikey",
    "token",
    "secret",
    "signature",
    "sig",
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "credential",
    "credentials",
    "cookie",
    "session",
    "sessionid",
    "assertion",
    "jwt",
    "bearer",
    "otp",
];

const CREDENTIAL_NAME_ENDINGS: &[&str] = &[
    "key",
    "keyid",
    "token",
    "secret",
    "signature",
    "sig",
    "password",
    "passwd",
    "credential",
    "credentials",
    "authorization",
    "cookie",
];

const CREDENTIAL_NAMES: &[&str] = &["code"];
const AUTH_SCHEMES: &[&str] = &["basic", "bearer", "digest", "negotiate", "token"];
const MAX_URL_NESTING: usize = 8;

fn is_credential_name(name: &str) -> bool {
    CREDENTIAL_NAMES
        .iter()
        .any(|known| name.eq_ignore_ascii_case(known))
        || is_credential_label(name)
}

fn is_credential_label(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    CREDENTIAL_NAME_ENDINGS
        .iter()
        .any(|ending| lower.ends_with(ending))
        || name_words(name).any(|word| {
            CREDENTIAL_WORDS
                .iter()
                .any(|known| word.eq_ignore_ascii_case(known))
        })
}

fn name_words(name: &str) -> impl Iterator<Item = &str> {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .flat_map(|run| {
            let mut rest = run;
            std::iter::from_fn(move || {
                let bytes = rest.as_bytes();
                let end = (1..bytes.len())
                    .find(|&i| bytes[i - 1].is_ascii_lowercase() && bytes[i].is_ascii_uppercase())
                    .unwrap_or(bytes.len());
                let (word, tail) = rest.split_at(end);
                rest = tail;
                (!word.is_empty()).then_some(word)
            })
        })
}

fn is_value_end(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '<' | '>' | ')' | ']' | '}' | '`' | '&' | ',' | ';' | '”' | '’' | '»'
        )
}

fn assignment_name(before: &str) -> &str {
    let unquoted = before.strip_suffix(['"', '\'']).unwrap_or(before);
    let start = unquoted
        .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .len();
    &unquoted[start..]
}

fn credential_value(rest: &str) -> std::ops::Range<usize> {
    let value = rest.trim_start_matches([' ', '\t']);
    let mut chars = value.chars();
    let closing = match chars.next() {
        Some(quote @ ('"' | '\'' | '`')) => Some(quote),
        Some('“') => Some('”'),
        Some('‘') => Some('’'),
        _ => None,
    };
    if let Some(closing) = closing {
        let inner = chars.as_str();
        let mut escaped = false;
        let end = inner
            .char_indices()
            .find(|&(_, c)| {
                let closes = c == closing && !escaped;
                escaped = c == '\\' && !escaped;
                closes || c == '\n'
            })
            .map_or(inner.len(), |(at, _)| at);
        let start = rest.len() - inner.len();
        return start..start + end;
    }
    let after_scheme = value
        .find(|c: char| !c.is_ascii_alphabetic())
        .filter(|&end| {
            AUTH_SCHEMES
                .iter()
                .any(|scheme| value[..end].eq_ignore_ascii_case(scheme))
                && value[end..].starts_with([' ', '\t'])
        })
        .map(|end| value[end..].trim_start_matches([' ', '\t']));
    let secret = after_scheme.unwrap_or(value);
    let start = rest.len() - secret.len();
    let end = secret.find(is_value_end).unwrap_or(secret.len());
    start..start + end
}

fn sanitize_assignments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['=', ':']) {
        let name = assignment_name(&rest[..at]);
        let credential = if rest.as_bytes()[at] == b'=' {
            is_credential_name(name)
        } else {
            is_credential_label(name)
        };
        out.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
        if credential {
            let value = credential_value(rest);
            out.push_str(&rest[..value.start]);
            if !value.is_empty() {
                out.push_str(REDACTED);
            }
            rest = &rest[value.end..];
        }
    }
    out.push_str(rest);
    out
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-decodes a URL query parameter name (`%XX` and `+` → space) for
/// credential classification without altering the original parameter spelling.
fn percent_decode_query_name(name: &str) -> std::borrow::Cow<'_, str> {
    let bytes = name.as_bytes();
    if !bytes.contains(&b'%') && !bytes.contains(&b'+') {
        return std::borrow::Cow::Borrowed(name);
    }
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                    decoded.push((hi << 4) | lo);
                    i += 3;
                } else {
                    decoded.push(b'%');
                    i += 1;
                }
            }
            b'+' => {
                decoded.push(b' ');
                i += 1;
            }
            b => {
                decoded.push(b);
                i += 1;
            }
        }
    }
    std::borrow::Cow::Owned(String::from_utf8_lossy(&decoded).into_owned())
}

fn sanitize_url_at(url: &str, depth: usize) -> String {
    let (url, fragment) = match url.split_once('#') {
        Some((url, fragment)) => (url, Some(fragment)),
        None => (url, None),
    };
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    let mut sanitized = String::with_capacity(url.len());
    let authority = base.find("://").map_or(0, |scheme| scheme + 3);
    let host = base[authority..]
        .find('/')
        .map_or(base.len(), |path| authority + path);
    match base[authority..host].rfind('@') {
        Some(at) => {
            sanitized.push_str(&base[..authority]);
            sanitized.push_str(REDACTED);
            sanitized.push_str(&base[authority + at..]);
        }
        None => sanitized.push_str(base),
    }
    if let Some(query) = query {
        sanitized.push('?');
        for (i, pair) in query.split('&').enumerate() {
            if i > 0 {
                sanitized.push('&');
            }
            match pair.split_once('=') {
                Some((name, value))
                    if !value.is_empty()
                        && is_credential_name(&percent_decode_query_name(name)) =>
                {
                    sanitized.push_str(name);
                    sanitized.push('=');
                    sanitized.push_str(REDACTED);
                }
                Some((name, value)) => {
                    sanitized.push_str(name);
                    sanitized.push('=');
                    if depth < MAX_URL_NESTING {
                        sanitized.push_str(&sanitize_text_at(value, depth + 1));
                    } else {
                        sanitized.push_str(REDACTED);
                    }
                }
                None => sanitized.push_str(pair),
            }
        }
    }
    if let Some(fragment) = fragment {
        sanitized.push('#');
        if !fragment.is_empty() {
            sanitized.push_str(REDACTED);
        }
    }
    sanitized
}

fn sanitize_text_at(text: &str, depth: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(separator) = rest.find("://") {
        let start = rest[..separator]
            .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            .len();
        if start == separator {
            out.push_str(&sanitize_assignments(&rest[..separator + 3]));
            rest = &rest[separator + 3..];
            continue;
        }
        let end = rest[separator..]
            .find(|c: char| is_value_end(c) && c != '&' && c != ',' && c != ';')
            .map_or(rest.len(), |at| separator + at);
        out.push_str(&sanitize_assignments(&rest[..start]));
        out.push_str(&sanitize_url_at(&rest[start..end], depth));
        rest = &rest[end..];
    }
    out.push_str(&sanitize_assignments(rest));
    out
}

/// `ai.internal._sanitize_text(text: string) -> string throws never`
#[unsafe(export_name = "__baml_rust_F_2_ai_1_8_internal_16__usanitize_utext")]
pub unsafe extern "C" fn ai_internal_sanitize_text(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let text_val = unsafe { arg_at(argv, 0) };
    let Some(text) = (unsafe { read_str(text_val) }) else {
        unsafe { write_out(out, text_val) };
        return;
    };
    let sanitized = sanitize_text_at(text, 0);
    let val = if sanitized == text {
        text_val
    } else {
        w.alloc_string_val(&sanitized)
    };
    unsafe { write_out(out, val) };
}

/// `ai.internal._sanitize_request_header(name: string, value: string) -> string throws never`
#[unsafe(export_name = "__baml_rust_F_2_ai_1_8_internal_27__usanitize_urequest_uheader")]
pub unsafe extern "C" fn ai_internal_sanitize_request_header(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let name_val = unsafe { arg_at(argv, 0) };
    let value_val = unsafe { arg_at(argv, 1) };
    let Some(name) = (unsafe { read_str(name_val) }) else {
        unsafe { write_out(out, value_val) };
        return;
    };
    if is_credential_name(name) {
        let val = w.alloc_string_val(REDACTED);
        unsafe { write_out(out, val) };
    } else {
        unsafe { write_out(out, value_val) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_url_redacts_percent_encoded_credential_query_names() {
        assert_eq!(
            sanitize_text_at("https://example.test/?api_ke%79=secret", 0),
            "https://example.test/?api_ke%79=REDACTED"
        );
        assert_eq!(
            sanitize_text_at("https://example.test/?api%5Fkey=secret&page%5fnum=2", 0),
            "https://example.test/?api%5Fkey=REDACTED&page%5fnum=2"
        );
        assert_eq!(
            sanitize_text_at("https://example.test/?api+key=secret&q=ok", 0),
            "https://example.test/?api+key=REDACTED&q=ok"
        );
        assert_eq!(
            sanitize_text_at("https://example.test/?%61%70%69%5f%6b%65%79=s", 0),
            "https://example.test/?%61%70%69%5f%6b%65%79=REDACTED"
        );
    }

    #[test]
    fn noop_span_id_vtable_eq_and_hash() {
        let vt = arc_payload_vtable_eq::<NoopSpanId>();
        let mk = |id: u64| {
            let raw = Arc::into_raw(Arc::new(NoopSpanId { id }))
                .cast_mut()
                .cast::<c_void>();
            unsafe { RustInstanceData::new(raw, Some(vt)) }
        };
        let a1 = mk(42);
        let a2 = mk(42);
        let b = mk(43);
        let eq_fn = vt.eq_fn.expect("NoopSpanId vtable must define eq_fn");
        let hash_fn = vt.hash_fn.expect("NoopSpanId vtable must define hash_fn");
        unsafe {
            assert!(eq_fn(a1.data().cast_const(), a2.data().cast_const()));
            assert!(!eq_fn(a1.data().cast_const(), b.data().cast_const()));
            assert_eq!(
                hash_fn(a1.data().cast_const()),
                hash_fn(a2.data().cast_const())
            );
        }
    }
}

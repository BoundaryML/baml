//! Bridge3 live handle operations over `bex2_heap` via pooled [`bex2_embed::inline::Guest`]
//! mutators and [`bex2_embed::heap::Worker`] / [`bex2_embed::heap::RootScope`].
//!
//! Soundness invariants enforced here:
//! - Every op acquires `lib.enter()` so `Library::stop()` drains all in-flight handle ops
//!   before tearing down the engine (H5).
//! - Every multi-step worker op uses `Worker::with_root_scope` (RAII root cleanup, H4).
//! - Every handle insertion roots in `bex2_heap::GcRootTable` via `HandleTable::issue_value` (H5).
//! - `downgrade` and `upgrade` run inside `on_guest_blocking` so they cannot race with
//!   STW GC, and `upgrade` deduplicates through Layer 1 `GcRootTable` + Layer 2 `by_root` (H2).
//! - Variable-size output ops use Option A1 atomic staging: copy directly on fast path,
//!   or stage `(bytes, holds)` in `lib.kept` under a fresh `take_id` on `TOO_SMALL` so
//!   mutators and handle refcounts execute strictly once and `HostValueHold`s stay alive
//!   until the host receives the bytes (H3).
//! - `field_get` and `field_set` verify `expected_type_id` via O(1) `ClassObject`
//!   pointer check (H9), and container mutations validate elements against the
//!   container's reified `TypeObject` (H8).

use std::cell::RefCell;

use bex2_abi::{OSWorker, value_as_raw_ptr, value_layout};
use bex2_embed::heap::{ObjectLayout, Root, RootScope, TypeRef, Value, Worker};
use bex2_heap_types::TypeObject;

use crate::{
    decode::{Inputs, decode_alloc_slots, decode_slot_value},
    encode::{
        Encoder, class_of, handle_kind_of_value, handle_type_id_of_value, qualified_class_name,
    },
    engine::Cx,
    handles::UpgradeResult,
    hostvalue::{HostValueHold, SyncDecodeTx},
    library::Library,
    program::{RuntimeType, Ty, TypeId, TypeKind},
    scan::substitute,
};

// Return codes duplicated here so `handle_ops` compiles with or without `--features library`.
pub const RC_OK: i32 = 0;
pub const RC_TOO_SMALL: i32 = 1;
pub const RC_EMPTY: i32 = 2;
pub const RC_UNKNOWN_HANDLE: i32 = 5;
pub const RC_ERR_NOT_INITIALIZED: i32 = -1;
pub const RC_ERR_INVALID_ARGUMENT: i32 = -2;
pub const RC_ERR_INTERNAL: i32 = -4;
pub const RC_ERR_TYPE_MISMATCH: i32 = -5;
pub const RC_ERR_INDEX_OUT_OF_BOUNDS: i32 = -6;
pub const RC_ERR_KEY_NOT_FOUND: i32 = -7;
pub const RC_ERR_INVALID_OPERATION: i32 = -9;
pub const RC_ERR_FIELD_NOT_FOUND: i32 = -10;

/// Structured thread-local error reported by `baml_lib_last_error`.
#[derive(Clone, Debug)]
struct LastError {
    code: i32,
    kind: &'static str,
    message: String,
    expected: Option<String>,
    actual: Option<String>,
}

thread_local! {
    static LAST_ERROR: RefCell<Option<LastError>> = const { RefCell::new(None) };
}

/// Clears the calling thread's last handle-op error. Called at the entry of
/// every Bridge3 `baml_lib_*` handle function.
pub fn clear_last_error() {
    LAST_ERROR.with(|slot| *slot.borrow_mut() = None);
}

pub fn set_last_error(code: i32, kind: &'static str, message: impl Into<String>) -> i32 {
    LAST_ERROR.with(|slot| {
        *slot.borrow_mut() = Some(LastError {
            code,
            kind,
            message: message.into(),
            expected: None,
            actual: None,
        });
    });
    code
}

pub fn set_last_error_detail(
    code: i32,
    kind: &'static str,
    message: impl Into<String>,
    expected: Option<String>,
    actual: Option<String>,
) -> i32 {
    LAST_ERROR.with(|slot| {
        *slot.borrow_mut() = Some(LastError {
            code,
            kind,
            message: message.into(),
            expected,
            actual,
        });
    });
    code
}

/// Serializes the calling thread's last error as UTF-8 JSON (empty when none).
pub fn last_error_json() -> Vec<u8> {
    LAST_ERROR.with(|slot| {
        let borrow = slot.borrow();
        let Some(err) = borrow.as_ref() else {
            return Vec::new();
        };
        let mut obj = serde_json::json!({
            "code": err.code,
            "kind": err.kind,
            "message": err.message,
        });
        if let Some(exp) = &err.expected {
            obj["expected"] = serde_json::json!(exp);
        }
        if let Some(act) = &err.actual {
            obj["actual"] = serde_json::json!(act);
        }
        obj.to_string().into_bytes()
    })
}

/// Variable-size output payload produced by a handle operation before staging.
pub struct OutputPayload {
    pub bytes: Vec<u8>,
    pub holds: Vec<HostValueHold>,
}

/// Option A1 output staging: copies directly into `buf` on fast path (dropping
/// `holds` after copy), or stages `(bytes, holds)` in `lib.kept` under a fresh
/// `take_id` on `RC_TOO_SMALL` so the host fetches it via `baml_lib_take`.
pub fn stage_output(lib: &Library, payload: OutputPayload, buf: &mut [u8]) -> (i32, usize, u64) {
    let len = payload.bytes.len();
    if len <= buf.len() {
        buf[..len].copy_from_slice(&payload.bytes);
        drop(payload.holds);
        (RC_OK, len, 0)
    } else {
        let take_id = lib.new_take_id();
        lib.keep(take_id, payload.bytes, payload.holds);
        (RC_TOO_SMALL, len, take_id)
    }
}

fn on_guest<R>(lib: &Library, f: impl FnOnce(*mut OSWorker) -> Result<R, i32>) -> Result<R, i32> {
    let Some(_active) = lib.enter() else {
        return Err(set_last_error(
            RC_ERR_NOT_INITIALIZED,
            "not_initialized",
            "the library is shutting down",
        ));
    };
    match lib.engine.on_guest_blocking(f) {
        Some(res) => res,
        None => Err(set_last_error(
            RC_ERR_INTERNAL,
            "internal",
            "guest worker panicked during handle operation",
        )),
    }
}

fn resolve_live(lib: &Library, worker: &OSWorker, handle: u64) -> Result<Value, i32> {
    lib.handles.resolve_value(worker, handle).ok_or_else(|| {
        set_last_error(
            RC_UNKNOWN_HANDLE,
            "stale_handle",
            format!("unknown or released handle {handle:#x}"),
        )
    })
}

fn type_from_type_ref_opt(lib: &Library, tp: TypeRef) -> Option<Ty> {
    let realized = unsafe { &tp.as_ref().ty };
    lib.program.ty_of_type_value(realized).ok()
}

fn type_from_type_ref_strict(lib: &Library, tp: TypeRef, context: &str) -> Result<Ty, i32> {
    type_from_type_ref_opt(lib, tp).ok_or_else(|| {
        set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            format!("{context}: runtime type is not representable at the boundary"),
        )
    })
}

fn is_immediate_only_ty(ty: &Ty) -> bool {
    match ty {
        Ty::Alias(_, body) => is_immediate_only_ty(body),
        Ty::Int
        | Ty::Float
        | Ty::Bool
        | Ty::Null
        | Ty::Enum(_)
        | Ty::EnumVariant(..)
        | Ty::Literal(_)
        | Ty::Never => true,
        _ => false,
    }
}

/// Resolves `field.ty` on a class instance `val`, substituting reified generic
/// type arguments if `def.type_params > 0`.
fn resolve_class_field_ty(
    lib: &Library,
    val: Value,
    def: &crate::program::TypeDef,
    field: &crate::program::Field,
    strict_generic_args: bool,
) -> Result<Ty, i32> {
    if def.type_params == 0 {
        return Ok(field.ty.clone());
    }
    let mut targs = Vec::with_capacity(def.type_params as usize);
    for i in 0..def.type_params as usize {
        let ta_tp = Worker::instance_type_arg(val, i).and_then(Worker::value_as_type);
        let ta = if strict_generic_args {
            let tp = ta_tp.ok_or_else(|| {
                set_last_error(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    format!(
                        "generic type argument {i} of `{}` is missing",
                        def.qualified_name
                    ),
                )
            })?;
            type_from_type_ref_strict(
                lib,
                tp,
                &format!("field `{}` of `{}`", field.name, def.qualified_name),
            )?
        } else {
            ta_tp
                .and_then(|tp| type_from_type_ref_opt(lib, tp))
                .unwrap_or(Ty::Unknown)
        };
        targs.push(ta);
    }
    Ok(substitute(&field.ty, &targs))
}

fn mark_template_type_args<N: Clone>(ty: &baml_type::TyTemplate<N>, used: &mut [bool]) {
    use baml_type::TyTemplate;
    match ty {
        TyTemplate::TypeArgRef(i) => {
            if let Some(slot) = used.get_mut(*i as usize) {
                *slot = true;
            }
        }
        TyTemplate::Class(_, args) => {
            for a in args {
                mark_template_type_args(a, used);
            }
        }
        TyTemplate::Interface(_, args, assoc) => {
            for a in args {
                mark_template_type_args(a, used);
            }
            for (_, a) in assoc {
                mark_template_type_args(a, used);
            }
        }
        TyTemplate::List(inner) => mark_template_type_args(inner, used),
        TyTemplate::Map { key, value } => {
            mark_template_type_args(key, used);
            mark_template_type_args(value, used);
        }
        TyTemplate::Tuple(items) | TyTemplate::Union(items) => {
            for item in items {
                mark_template_type_args(item, used);
            }
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            for p in params {
                mark_template_type_args(&p.ty, used);
            }
            mark_template_type_args(ret, used);
            mark_template_type_args(throws, used);
        }
        TyTemplate::Future(v, e) => {
            mark_template_type_args(v, used);
            mark_template_type_args(e, used);
        }
        TyTemplate::AssociatedTypeProjection {
            base, interface, ..
        } => {
            mark_template_type_args(base, used);
            for g in &interface.generics {
                mark_template_type_args(g, used);
            }
            for (_, a) in &interface.associated_types {
                mark_template_type_args(a, used);
            }
        }
        TyTemplate::Null
        | TyTemplate::Bool
        | TyTemplate::Int
        | TyTemplate::Bigint
        | TyTemplate::Float
        | TyTemplate::String
        | TyTemplate::Uint8Array
        | TyTemplate::Unknown
        | TyTemplate::Never
        | TyTemplate::Type
        | TyTemplate::Resource
        | TyTemplate::PromptAst
        | TyTemplate::Literal(..)
        | TyTemplate::Enum(_)
        | TyTemplate::EnumVariant(..)
        | TyTemplate::TypeAlias(_) => {}
    }
}

/// Validates that `val` is a concrete `InstanceObject` matching `expected_type_id`
/// (either a class `TypeId` or an interface `TypeId` with declared fields),
/// returning its resolved field `Ty` and concrete 0-based field index.
/// When `strict_generic_args` is `true` (used by `field_set`), any unrepresentable
/// generic type argument is rejected rather than falling back to `Ty::Unknown`.
fn validate_instance_field(
    lib: &Library,
    w: &OSWorker,
    val: Value,
    expected_type_id: TypeId,
    field_idx: u32,
    strict_generic_args: bool,
) -> Result<(Ty, usize), i32> {
    if (expected_type_id as usize) >= lib.program.types.len() {
        return Err(set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            format!("unknown expected_type_id {expected_type_id}"),
        ));
    }
    let def = lib.program.type_def(expected_type_id);
    if unsafe { value_layout(val) } != Some(ObjectLayout::Instance) {
        return Err(set_last_error_detail(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            format!(
                "expected instance of `{}`, got non-instance handle",
                def.qualified_name
            ),
            Some(def.qualified_name.clone()),
            None,
        ));
    }
    let Some(actual_cls) = class_of(val) else {
        return Err(set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            "handle has no runtime class",
        ));
    };
    match (&def.runtime, &def.kind) {
        (RuntimeType::Class(want_cls), TypeKind::Class { fields, .. }) => {
            if actual_cls != *want_cls {
                let actual_name = qualified_class_name(actual_cls);
                return Err(set_last_error_detail(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    format!(
                        "expected instance of `{}`, got `{actual_name}`",
                        def.qualified_name
                    ),
                    Some(def.qualified_name.clone()),
                    Some(actual_name),
                ));
            }
            let idx = field_idx as usize;
            let Some(field) = fields.get(idx) else {
                return Err(set_last_error(
                    RC_ERR_FIELD_NOT_FOUND,
                    "field_not_found",
                    format!(
                        "field index {field_idx} out of range for `{}` ({} fields)",
                        def.qualified_name,
                        fields.len()
                    ),
                ));
            };
            let fty = resolve_class_field_ty(lib, val, def, field, strict_generic_args)?;
            Ok((fty, field.slot_index))
        }
        (RuntimeType::Interface(iface_ptr), TypeKind::Interface { fields }) => {
            let slot_idx = match unsafe {
                bex2_runtime::ops::resolve_virtual_field_slot_index(w, val, *iface_ptr, field_idx)
            } {
                Ok(slot_idx) => slot_idx,
                Err("field_out_of_range") => {
                    return Err(set_last_error(
                        RC_ERR_FIELD_NOT_FOUND,
                        "field_not_found",
                        format!(
                            "interface field index {field_idx} out of range for `{}`",
                            def.qualified_name
                        ),
                    ));
                }
                Err(_) => {
                    let actual_name = qualified_class_name(actual_cls);
                    return Err(set_last_error_detail(
                        RC_ERR_TYPE_MISMATCH,
                        "type_mismatch",
                        format!(
                            "class `{actual_name}` does not implement interface `{}`",
                            def.qualified_name
                        ),
                        Some(def.qualified_name.clone()),
                        Some(actual_name),
                    ));
                }
            };
            let cls_type_args = usize::from(unsafe { *actual_cls.as_ref().type_args() });
            let Some(concrete_idx) = slot_idx.checked_sub(cls_type_args) else {
                return Err(set_last_error(
                    RC_ERR_FIELD_NOT_FOUND,
                    "field_not_found",
                    format!(
                        "interface field index {field_idx} resolved to invalid slot {slot_idx}"
                    ),
                ));
            };
            let fty = if let Some(concrete_tid) = lib.program.class_id(actual_cls) {
                let concrete_def = lib.program.type_def(concrete_tid);
                if let TypeKind::Class {
                    fields: cfields,
                    physical_field_tys,
                    ..
                } = &concrete_def.kind
                {
                    if let Some(cf) = cfields.iter().find(|f| f.slot_index == concrete_idx) {
                        resolve_class_field_ty(lib, val, concrete_def, cf, strict_generic_args)?
                    } else if let Some(raw_ty) = physical_field_tys.get(concrete_idx) {
                        let tmp = crate::program::Field {
                            name: fields
                                .get(field_idx as usize)
                                .map_or_else(|| format!("slot_{concrete_idx}"), |f| f.name.clone()),
                            ty: raw_ty.clone(),
                            slot_index: concrete_idx,
                        };
                        resolve_class_field_ty(lib, val, concrete_def, &tmp, strict_generic_args)?
                    } else {
                        fields
                            .get(field_idx as usize)
                            .map_or(Ty::Unknown, |f| f.ty.clone())
                    }
                } else {
                    fields
                        .get(field_idx as usize)
                        .map_or(Ty::Unknown, |f| f.ty.clone())
                }
            } else if let Some(cls_field) =
                unsafe { actual_cls.as_ref().fields().get(concrete_idx) }
            {
                let mut used_targs = vec![false; cls_type_args];
                mark_template_type_args(&cls_field.ty, &mut used_targs);
                let mut targs = Vec::with_capacity(cls_type_args);
                for (i, is_used) in used_targs.into_iter().enumerate() {
                    if !is_used {
                        targs.push(Ty::Unknown);
                        continue;
                    }
                    let ta_tp = Worker::instance_type_arg(val, i).and_then(Worker::value_as_type);
                    let ta = if strict_generic_args {
                        let tp = ta_tp.ok_or_else(|| {
                            set_last_error(
                                RC_ERR_TYPE_MISMATCH,
                                "type_mismatch",
                                format!(
                                    "generic type argument {i} of `{}` is missing",
                                    qualified_class_name(actual_cls)
                                ),
                            )
                        })?;
                        type_from_type_ref_strict(
                            lib,
                            tp,
                            &format!(
                                "field `{}` of `{}`",
                                &*cls_field.name,
                                qualified_class_name(actual_cls)
                            ),
                        )?
                    } else {
                        ta_tp
                            .and_then(|tp| type_from_type_ref_opt(lib, tp))
                            .unwrap_or(Ty::Unknown)
                    };
                    targs.push(ta);
                }
                lib.program
                    .ty_of_template_with_args(&cls_field.ty, &targs)
                    .unwrap_or_else(|_| {
                        fields
                            .get(field_idx as usize)
                            .map_or(Ty::Unknown, |f| f.ty.clone())
                    })
            } else {
                fields
                    .get(field_idx as usize)
                    .map_or(Ty::Unknown, |f| f.ty.clone())
            };
            Ok((fty, concrete_idx))
        }
        _ => Err(set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            format!("type `{}` does not expose fields", def.qualified_name),
        )),
    }
}

// ============================================================================
// Allocation & Snapshot
// ============================================================================

pub fn alloc(lib: &Library, type_id: u32, bytes: &[u8]) -> Result<u64, i32> {
    if (type_id as usize) >= lib.program.types.len() {
        return Err(set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            format!("unknown type_id {type_id}"),
        ));
    }
    let def = lib.program.type_def(type_id);
    match &def.kind {
        TypeKind::Class {
            constructible: true,
            ..
        } => {}
        TypeKind::Class {
            constructible: false,
            ..
        } => {
            return Err(set_last_error(
                RC_ERR_INVALID_OPERATION,
                "invalid_operation",
                format!(
                    "class `{}` cannot be constructed from host (contains hidden fields)",
                    def.qualified_name
                ),
            ));
        }
        _ => {
            return Err(set_last_error(
                RC_ERR_INVALID_OPERATION,
                "invalid_operation",
                format!(
                    "type `{}` cannot be allocated via baml_lib_alloc",
                    def.qualified_name
                ),
            ));
        }
    }
    if def.type_params > 0 {
        return Err(set_last_error(
            RC_ERR_INVALID_OPERATION,
            "invalid_operation",
            format!(
                "generic class `{}` requires baml_lib_alloc_typed with type arguments",
                def.qualified_name
            ),
        ));
    }
    let ty = Ty::Class(type_id);
    alloc_for_ty(lib, &ty, bytes)
}

pub fn alloc_typed(lib: &Library, type_json: &[u8], bytes: &[u8]) -> Result<u64, i32> {
    let json: serde_json::Value = serde_json::from_slice(type_json).map_err(|e| {
        set_last_error(
            RC_ERR_INVALID_ARGUMENT,
            "invalid_argument",
            format!("invalid type JSON: {e}"),
        )
    })?;
    let ty = lib.program.ty_from_describe(&json).map_err(|e| {
        set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            format!("invalid type descriptor: {e}"),
        )
    })?;
    if is_immediate_only_ty(&ty) {
        return Err(set_last_error(
            RC_ERR_INVALID_OPERATION,
            "invalid_operation",
            "cannot allocate an immediate-only type (int/float/bool/null/enum) as a handle",
        ));
    }
    alloc_for_ty(lib, &ty, bytes)
}

fn alloc_for_ty(lib: &Library, ty: &Ty, bytes: &[u8]) -> Result<u64, i32> {
    on_guest(lib, |worker| {
        let mut cx = Cx { worker };
        let inputs = Inputs {
            program: &lib.program,
            handles: &lib.handles,
            call_host_values: &lib.call_host_values,
            call: 0,
            captured: None,
        };
        let mut tx = SyncDecodeTx::new();
        let val = decode_alloc_slots(&inputs, &mut cx, ty, bytes, &mut tx)
            .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?;
        if handle_kind_of_value(val).is_none() {
            return Err(set_last_error(
                RC_ERR_INVALID_OPERATION,
                "invalid_operation",
                "allocated value is not a handle-bearing heap object",
            ));
        }
        let hid = lib
            .handles
            .issue_value(cx.worker(), val)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "internal", e))?;
        tx.commit();
        Ok(hid)
    })
}

// ============================================================================
// Fields (H9: expected_type_id verified)
// ============================================================================

pub fn field_get(
    lib: &Library,
    handle: u64,
    expected_type_id: u32,
    field_idx: u32,
) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let w = unsafe { &mut *worker };
        let val = resolve_live(lib, w, handle)?;
        let (_fty, idx) = validate_instance_field(lib, w, val, expected_type_id, field_idx, false)?;
        let field_val = Worker::instance_field(val, idx).ok_or_else(|| {
            set_last_error(
                RC_ERR_FIELD_NOT_FOUND,
                "field_not_found",
                format!("field index {field_idx} unreadable"),
            )
        })?;
        let mut enc = Encoder {
            worker: w,
            program: &lib.program,
            handles: &lib.handles,
            realized_types: &lib.realized_types,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_value_held(field_val, &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

pub fn field_set(
    lib: &Library,
    handle: u64,
    expected_type_id: u32,
    field_idx: u32,
    bytes: &[u8],
) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        w.with_root_scope(|scope| {
            let val = resolve_live(lib, scope.worker().raw(), handle)?;
            let (fty, idx) = validate_instance_field(
                lib,
                scope.worker().raw(),
                val,
                expected_type_id,
                field_idx,
                true,
            )?;
            let r_obj = scope.push(val);
            let mut tx = SyncDecodeTx::new();
            let new_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call_host_values: &lib.call_host_values,
                    call: 0,
                    captured: None,
                };
                decode_slot_value(&inputs, &mut cx, &fty, bytes, &mut tx)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let live_obj = scope.get(r_obj);
            if !scope.worker().instance_field_set(live_obj, idx, new_val) {
                return Err(set_last_error(
                    RC_ERR_FIELD_NOT_FOUND,
                    "field_not_found",
                    format!("field index {field_idx} write failed"),
                ));
            }
            tx.commit();
            Ok(())
        })
    })
}

// ============================================================================
// Lists
// ============================================================================

fn expect_list_raw(lib: &Library, worker: &OSWorker, handle: u64) -> Result<(Value, TypeRef), i32> {
    let val = resolve_live(lib, worker, handle)?;
    let Some(elem_tp) = Worker::list_elem_type(val) else {
        return Err(set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            "handle does not name a list",
        ));
    };
    Ok((val, elem_tp))
}

fn expect_list_write(
    lib: &Library,
    worker: &OSWorker,
    handle: u64,
) -> Result<(Value, Ty, TypeRef), i32> {
    let (val, elem_tp) = expect_list_raw(lib, worker, handle)?;
    let elem_ty = type_from_type_ref_strict(lib, elem_tp, "list element write")?;
    Ok((val, elem_ty, elem_tp))
}

pub fn list_len(lib: &Library, handle: u64) -> Result<u64, i32> {
    on_guest(lib, |worker| {
        let (val, _) = expect_list_raw(lib, unsafe { &*worker }, handle)?;
        let len = Worker::list_len(val).ok_or_else(|| {
            set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a list",
            )
        })?;
        Ok(len as u64)
    })
}

pub fn list_get(lib: &Library, handle: u64, index: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let w = unsafe { &mut *worker };
        let (val, _) = expect_list_raw(lib, w, handle)?;
        let len = Worker::list_len(val).unwrap_or(0);
        let idx = usize::try_from(index).unwrap_or(usize::MAX);
        let Some(elem) = Worker::list_get(val, idx) else {
            return Err(set_last_error(
                RC_ERR_INDEX_OUT_OF_BOUNDS,
                "index_out_of_bounds",
                format!("list index {index} out of bounds for length {len}"),
            ));
        };
        let mut enc = Encoder {
            worker: w,
            program: &lib.program,
            handles: &lib.handles,
            realized_types: &lib.realized_types,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_value_held(elem, &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

pub fn list_set(lib: &Library, handle: u64, index: u64, bytes: &[u8]) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        w.with_root_scope(|scope| {
            let (val, elem_ty, _) = expect_list_write(lib, scope.worker().raw(), handle)?;
            let r_arr = scope.push(val);
            let mut tx = SyncDecodeTx::new();
            let elem_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call_host_values: &lib.call_host_values,
                    call: 0,
                    captured: None,
                };
                decode_slot_value(&inputs, &mut cx, &elem_ty, bytes, &mut tx)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let r_elem = scope.push(elem_val);
            let live_arr = scope.get(r_arr);
            let live_elem = scope.get(r_elem);
            if let Some(elem_tp) = Worker::list_elem_type(live_arr)
                && !matches!(
                    unsafe { bex2_abi::abi::value_layout(live_elem) },
                    Some(bex2_embed::heap::ObjectLayout::HostClosure)
                )
                && !scope.worker().is_type(live_elem, elem_tp)
            {
                return Err(set_last_error(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    "value does not match list runtime element type",
                ));
            }
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            let live_arr = scope.get(r_arr);
            let live_elem = scope.get(r_elem);
            scope
                .worker()
                .list_set(live_arr, idx, live_elem)
                .map_err(|len| {
                    set_last_error(
                        RC_ERR_INDEX_OUT_OF_BOUNDS,
                        "index_out_of_bounds",
                        format!("list index {index} out of bounds for length {len}"),
                    )
                })?;
            tx.commit();
            Ok(())
        })
    })
}

pub fn list_insert(lib: &Library, handle: u64, index: u64, bytes: &[u8]) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        w.with_root_scope(|scope| {
            let (val, elem_ty, _) = expect_list_write(lib, scope.worker().raw(), handle)?;
            let r_arr = scope.push(val);
            let mut tx = SyncDecodeTx::new();
            let elem_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call_host_values: &lib.call_host_values,
                    call: 0,
                    captured: None,
                };
                decode_slot_value(&inputs, &mut cx, &elem_ty, bytes, &mut tx)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let r_elem = scope.push(elem_val);
            let live_arr = scope.get(r_arr);
            let live_elem = scope.get(r_elem);
            if let Some(elem_tp) = Worker::list_elem_type(live_arr)
                && !matches!(
                    unsafe { bex2_abi::abi::value_layout(live_elem) },
                    Some(bex2_embed::heap::ObjectLayout::HostClosure)
                )
                && !scope.worker().is_type(live_elem, elem_tp)
            {
                return Err(set_last_error(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    "value does not match list runtime element type",
                ));
            }
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            let live_arr = scope.get(r_arr);
            let live_elem = scope.get(r_elem);
            scope
                .worker()
                .list_insert(live_arr, idx, live_elem)
                .map(|_| ())
                .map_err(|len| {
                    set_last_error(
                        RC_ERR_INDEX_OUT_OF_BOUNDS,
                        "index_out_of_bounds",
                        format!("list insert index {index} out of bounds for length {len}"),
                    )
                })?;
            tx.commit();
            Ok(())
        })
    })
}

pub fn list_push(lib: &Library, handle: u64, bytes: &[u8]) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        w.with_root_scope(|scope| {
            let (val, elem_ty, _) = expect_list_write(lib, scope.worker().raw(), handle)?;
            let r_arr = scope.push(val);
            let mut tx = SyncDecodeTx::new();
            let elem_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call_host_values: &lib.call_host_values,
                    call: 0,
                    captured: None,
                };
                decode_slot_value(&inputs, &mut cx, &elem_ty, bytes, &mut tx)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let r_elem = scope.push(elem_val);
            let live_arr = scope.get(r_arr);
            let live_elem = scope.get(r_elem);
            if let Some(elem_tp) = Worker::list_elem_type(live_arr)
                && !matches!(
                    unsafe { bex2_abi::abi::value_layout(live_elem) },
                    Some(bex2_embed::heap::ObjectLayout::HostClosure)
                )
                && !scope.worker().is_type(live_elem, elem_tp)
            {
                return Err(set_last_error(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    "value does not match list runtime element type",
                ));
            }
            let live_arr = scope.get(r_arr);
            let live_elem = scope.get(r_elem);
            scope
                .worker()
                .list_push(live_arr, live_elem)
                .ok_or_else(|| {
                    set_last_error(
                        RC_ERR_TYPE_MISMATCH,
                        "type_mismatch",
                        "handle is not a list",
                    )
                })?;
            tx.commit();
            Ok(())
        })
    })
}

pub fn list_pop(lib: &Library, handle: u64) -> Result<Option<OutputPayload>, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        w.with_root_scope(|scope| {
            let (val, _) = expect_list_raw(lib, scope.worker().raw(), handle)?;
            let r_arr = scope.push(val);
            // Peek the last element and encode it BEFORE mutating the list so
            // an encoding failure leaves the list untouched.
            let peeked = loop {
                let Some(len) = Worker::list_len(val) else {
                    return Err(set_last_error(
                        RC_ERR_TYPE_MISMATCH,
                        "type_mismatch",
                        "handle is not a list",
                    ));
                };
                if len == 0 {
                    return Ok(None);
                }
                if let Some(elem) = Worker::list_get(val, len - 1) {
                    break elem;
                }
            };
            let r_peeked = scope.push(peeked);
            let mut out = Vec::new();
            let (holds, issued) = {
                let mut enc = Encoder {
                    worker: scope.worker().raw_mut(),
                    program: &lib.program,
                    handles: &lib.handles,
                    realized_types: &lib.realized_types,
                };
                enc.ref_value_held_with_handles(peeked, &mut out)
                    .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?
            };
            let live_arr = scope.get(r_arr);
            let popped = match scope.worker().list_pop(live_arr) {
                Some(Some(v)) => v,
                Some(None) => {
                    for h in issued {
                        lib.handles.release(h);
                    }
                    return Ok(None);
                }
                None => {
                    for h in issued {
                        lib.handles.release(h);
                    }
                    return Err(set_last_error(
                        RC_ERR_TYPE_MISMATCH,
                        "type_mismatch",
                        "handle is not a list",
                    ));
                }
            };
            if popped.to_words() == scope.get(r_peeked).to_words() {
                return Ok(Some(OutputPayload { bytes: out, holds }));
            }
            for h in issued {
                lib.handles.release(h);
            }
            drop(holds);
            out.clear();
            let mut enc = Encoder {
                worker: scope.worker().raw_mut(),
                program: &lib.program,
                handles: &lib.handles,
                realized_types: &lib.realized_types,
            };
            let holds = enc
                .ref_value_held(popped, &mut out)
                .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
            Ok(Some(OutputPayload { bytes: out, holds }))
        })
    })
}

pub fn list_remove(lib: &Library, handle: u64, index: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        w.with_root_scope(|scope| {
            let (val, _) = expect_list_raw(lib, scope.worker().raw(), handle)?;
            let r_arr = scope.push(val);
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            // Peek the target element and encode it BEFORE mutating the list so
            // an encoding failure leaves the list untouched.
            let Some(peeked) = Worker::list_get(val, idx) else {
                let len = Worker::list_len(val).unwrap_or(0);
                return Err(set_last_error(
                    RC_ERR_INDEX_OUT_OF_BOUNDS,
                    "index_out_of_bounds",
                    format!("list remove index {index} out of bounds for length {len}"),
                ));
            };
            let r_peeked = scope.push(peeked);
            let mut out = Vec::new();
            let (holds, issued) = {
                let mut enc = Encoder {
                    worker: scope.worker().raw_mut(),
                    program: &lib.program,
                    handles: &lib.handles,
                    realized_types: &lib.realized_types,
                };
                enc.ref_value_held_with_handles(peeked, &mut out)
                    .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?
            };
            let live_arr = scope.get(r_arr);
            let removed = match scope.worker().list_remove(live_arr, idx) {
                Ok(v) => v,
                Err(len) => {
                    for h in issued {
                        lib.handles.release(h);
                    }
                    return Err(set_last_error(
                        RC_ERR_INDEX_OUT_OF_BOUNDS,
                        "index_out_of_bounds",
                        format!("list remove index {index} out of bounds for length {len}"),
                    ));
                }
            };
            if removed.to_words() == scope.get(r_peeked).to_words() {
                return Ok(OutputPayload { bytes: out, holds });
            }
            for h in issued {
                lib.handles.release(h);
            }
            drop(holds);
            out.clear();
            let mut enc = Encoder {
                worker: scope.worker().raw_mut(),
                program: &lib.program,
                handles: &lib.handles,
                realized_types: &lib.realized_types,
            };
            let holds = enc
                .ref_value_held(removed, &mut out)
                .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
            Ok(OutputPayload { bytes: out, holds })
        })
    })
}

pub fn list_slice(lib: &Library, handle: u64, start: u64, end: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let w = unsafe { &mut *worker };
        let (val, _) = expect_list_raw(lib, w, handle)?;
        let s = usize::try_from(start).unwrap_or(usize::MAX);
        let e = usize::try_from(end).unwrap_or(usize::MAX);
        let items = Worker::list_slice_values(val, s, e).ok_or_else(|| {
            set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a list",
            )
        })?;
        let mut enc = Encoder {
            worker: w,
            program: &lib.program,
            handles: &lib.handles,
            realized_types: &lib.realized_types,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_values_seq_held(&items, &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

pub fn list_clear(lib: &Library, handle: u64) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let (val, _) = expect_list_raw(lib, w.raw(), handle)?;
        if !w.list_clear(val) {
            return Err(set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a list",
            ));
        }
        Ok(())
    })
}

// ============================================================================
// Maps
// ============================================================================

fn expect_map_raw(
    lib: &Library,
    worker: &OSWorker,
    handle: u64,
) -> Result<(Value, TypeRef, TypeRef), i32> {
    let val = resolve_live(lib, worker, handle)?;
    let Some((kt, vt)) = Worker::map_types(val) else {
        return Err(set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            "handle does not name a map",
        ));
    };
    Ok((val, kt, vt))
}

fn expect_map_key(lib: &Library, worker: &OSWorker, handle: u64) -> Result<(Value, Ty), i32> {
    let (val, kt, _) = expect_map_raw(lib, worker, handle)?;
    let key_ty = type_from_type_ref_strict(lib, kt, "map key lookup")?;
    Ok((val, key_ty))
}

fn expect_map_write(lib: &Library, worker: &OSWorker, handle: u64) -> Result<(Value, Ty, Ty), i32> {
    let (val, kt, vt) = expect_map_raw(lib, worker, handle)?;
    let key_ty = type_from_type_ref_strict(lib, kt, "map key write")?;
    let val_ty = type_from_type_ref_strict(lib, vt, "map value write")?;
    Ok((val, key_ty, val_ty))
}

pub fn map_len(lib: &Library, handle: u64) -> Result<u64, i32> {
    on_guest(lib, |worker| {
        let (val, _, _) = expect_map_raw(lib, unsafe { &*worker }, handle)?;
        let len = Worker::map_len(val).ok_or_else(|| {
            set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", "handle is not a map")
        })?;
        Ok(len as u64)
    })
}

pub fn map_has(lib: &Library, handle: u64, key_bytes: &[u8]) -> Result<bool, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        w.with_root_scope(|scope| {
            let (val, key_ty) = expect_map_key(lib, scope.worker().raw(), handle)?;
            let r_map = scope.push(val);
            let mut tx = SyncDecodeTx::new();
            let key_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call_host_values: &lib.call_host_values,
                    call: 0,
                    captured: None,
                };
                decode_slot_value(&inputs, &mut cx, &key_ty, key_bytes, &mut tx)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let live_map = scope.get(r_map);
            let present = scope
                .worker()
                .map_has(live_map, key_val)
                .map_err(|e| set_last_error(RC_ERR_INVALID_OPERATION, "map_error", e))?;
            tx.commit();
            Ok(present)
        })
    })
}

pub fn map_get(lib: &Library, handle: u64, key_bytes: &[u8]) -> Result<Option<OutputPayload>, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        w.with_root_scope(|scope| {
            let (val, key_ty) = expect_map_key(lib, scope.worker().raw(), handle)?;
            let r_map = scope.push(val);
            let mut tx = SyncDecodeTx::new();
            let key_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call_host_values: &lib.call_host_values,
                    call: 0,
                    captured: None,
                };
                decode_slot_value(&inputs, &mut cx, &key_ty, key_bytes, &mut tx)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let live_map = scope.get(r_map);
            let opt = scope
                .worker()
                .map_get_opt(live_map, key_val)
                .map_err(|e| set_last_error(RC_ERR_INVALID_OPERATION, "map_error", e))?;
            let Some(found_val) = opt else {
                tx.commit();
                return Ok(None);
            };
            let mut enc = Encoder {
                worker: scope.worker().raw_mut(),
                program: &lib.program,
                handles: &lib.handles,
                realized_types: &lib.realized_types,
            };
            let mut out = Vec::new();
            let holds = enc
                .ref_value_held(found_val, &mut out)
                .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
            tx.commit();
            Ok(Some(OutputPayload { bytes: out, holds }))
        })
    })
}

pub fn map_set(lib: &Library, handle: u64, key_bytes: &[u8], val_bytes: &[u8]) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        w.with_root_scope(|scope| {
            let (val, key_ty, val_ty) = expect_map_write(lib, scope.worker().raw(), handle)?;
            let r_map = scope.push(val);
            let mut tx = SyncDecodeTx::new();
            let key_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call_host_values: &lib.call_host_values,
                    call: 0,
                    captured: None,
                };
                decode_slot_value(&inputs, &mut cx, &key_ty, key_bytes, &mut tx)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let r_key = scope.push(key_val);
            let v = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call_host_values: &lib.call_host_values,
                    call: 0,
                    captured: None,
                };
                decode_slot_value(&inputs, &mut cx, &val_ty, val_bytes, &mut tx)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let r_val = scope.push(v);
            let live_map = scope.get(r_map);
            if let Some((kt, vt)) = Worker::map_types(live_map) {
                let live_key = scope.get(r_key);
                if !scope.worker().is_type(live_key, kt) {
                    return Err(set_last_error(
                        RC_ERR_TYPE_MISMATCH,
                        "type_mismatch",
                        "key does not match map runtime key type",
                    ));
                }
                let live_val = scope.get(r_val);
                if !matches!(
                    unsafe { bex2_abi::abi::value_layout(live_val) },
                    Some(bex2_embed::heap::ObjectLayout::HostClosure)
                ) && !scope.worker().is_type(live_val, vt)
                {
                    return Err(set_last_error(
                        RC_ERR_TYPE_MISMATCH,
                        "type_mismatch",
                        "value does not match map runtime value type",
                    ));
                }
            }
            let live_map = scope.get(r_map);
            let live_key = scope.get(r_key);
            let live_val = scope.get(r_val);
            if !scope.worker().map_set(live_map, live_key, live_val) {
                if let Some((exc, _ctx)) = scope.worker().take_exception() {
                    let r_exc = scope.push(exc);
                    let live_exc = scope.get(r_exc);
                    let msg = scope
                        .worker()
                        .format(live_exc)
                        .unwrap_or_else(|| "map set failed".to_string());
                    return Err(set_last_error(RC_ERR_INVALID_OPERATION, "map_error", msg));
                }
                return Err(set_last_error(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    "handle is not a map",
                ));
            }
            tx.commit();
            Ok(())
        })
    })
}

pub fn map_delete(
    lib: &Library,
    handle: u64,
    key_bytes: &[u8],
) -> Result<Option<OutputPayload>, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        w.with_root_scope(|scope| {
            let (val, key_ty) = expect_map_key(lib, scope.worker().raw(), handle)?;
            let r_map = scope.push(val);
            let mut tx = SyncDecodeTx::new();
            let key_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call_host_values: &lib.call_host_values,
                    call: 0,
                    captured: None,
                };
                decode_slot_value(&inputs, &mut cx, &key_ty, key_bytes, &mut tx)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let r_key = scope.push(key_val);
            // Peek and encode the target value BEFORE removing the entry so
            // an encoding failure leaves the map untouched.
            let live_map = scope.get(r_map);
            let live_key = scope.get(r_key);
            let opt = scope
                .worker()
                .map_get_opt(live_map, live_key)
                .map_err(|e| set_last_error(RC_ERR_INVALID_OPERATION, "map_error", e))?;
            let Some(peeked) = opt else {
                tx.commit();
                return Ok(None);
            };
            let r_peeked = scope.push(peeked);
            let mut out = Vec::new();
            let (holds, issued) = {
                let mut enc = Encoder {
                    worker: scope.worker().raw_mut(),
                    program: &lib.program,
                    handles: &lib.handles,
                    realized_types: &lib.realized_types,
                };
                enc.ref_value_held_with_handles(peeked, &mut out)
                    .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?
            };
            let live_map = scope.get(r_map);
            let live_key = scope.get(r_key);
            let removed_opt = match scope.worker().map_remove_opt(live_map, live_key) {
                Ok(opt) => opt,
                Err(e) => {
                    for h in issued {
                        lib.handles.release(h);
                    }
                    return Err(set_last_error(RC_ERR_INVALID_OPERATION, "map_error", e));
                }
            };
            let Some(removed_val) = removed_opt else {
                for h in issued {
                    lib.handles.release(h);
                }
                tx.commit();
                return Ok(None);
            };
            if removed_val.to_words() == scope.get(r_peeked).to_words() {
                tx.commit();
                return Ok(Some(OutputPayload { bytes: out, holds }));
            }
            for h in issued {
                lib.handles.release(h);
            }
            drop(holds);
            out.clear();
            let mut enc = Encoder {
                worker: scope.worker().raw_mut(),
                program: &lib.program,
                handles: &lib.handles,
                realized_types: &lib.realized_types,
            };
            let holds = enc
                .ref_value_held(removed_val, &mut out)
                .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
            tx.commit();
            Ok(Some(OutputPayload { bytes: out, holds }))
        })
    })
}

pub fn map_keys(lib: &Library, handle: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let (val, _, _) = expect_map_raw(lib, w.raw(), handle)?;
        // `Worker::map_entries` roots `val` and polls safepoints on seqlock retries (H4).
        let entries = w.map_entries(val).ok_or_else(|| {
            set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", "handle is not a map")
        })?;
        let mut enc = Encoder {
            worker: w.raw_mut(),
            program: &lib.program,
            handles: &lib.handles,
            realized_types: &lib.realized_types,
        };
        let mut out = Vec::new();
        let holds = enc
            .map_keys_held(&entries, &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

pub fn map_entries(lib: &Library, handle: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let (val, _, _) = expect_map_raw(lib, w.raw(), handle)?;
        // `Worker::map_entries` roots `val` and polls safepoints on seqlock retries (H4).
        let entries = w.map_entries(val).ok_or_else(|| {
            set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", "handle is not a map")
        })?;
        let mut enc = Encoder {
            worker: w.raw_mut(),
            program: &lib.program,
            handles: &lib.handles,
            realized_types: &lib.realized_types,
        };
        let mut out = Vec::new();
        let holds = enc
            .map_entries_ref_held(&entries, &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

pub fn map_clear(lib: &Library, handle: u64) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let (val, _, _) = expect_map_raw(lib, w.raw(), handle)?;
        if !w.map_clear(val) {
            return Err(set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a map",
            ));
        }
        Ok(())
    })
}

// ============================================================================
// Tuples
// ============================================================================

pub fn tuple_len(lib: &Library, handle: u64) -> Result<u64, i32> {
    on_guest(lib, |worker| {
        let val = resolve_live(lib, unsafe { &*worker }, handle)?;
        let len = Worker::tuple_len(val).ok_or_else(|| {
            set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a tuple",
            )
        })?;
        Ok(len as u64)
    })
}

pub fn tuple_get(lib: &Library, handle: u64, index: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let w = unsafe { &mut *worker };
        let val = resolve_live(lib, w, handle)?;
        let Some(len) = Worker::tuple_len(val) else {
            return Err(set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a tuple",
            ));
        };
        let idx = usize::try_from(index).unwrap_or(usize::MAX);
        let Some(elem) = Worker::tuple_get(val, idx) else {
            return Err(set_last_error(
                RC_ERR_INDEX_OUT_OF_BOUNDS,
                "index_out_of_bounds",
                format!("tuple index {index} out of bounds for length {len}"),
            ));
        };
        let mut enc = Encoder {
            worker: w,
            program: &lib.program,
            handles: &lib.handles,
            realized_types: &lib.realized_types,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_value_held(elem, &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

// ============================================================================
// Lifecycle, Identity, Weak Handles, Realized Types & Cycle-Safe Repr
// ============================================================================

pub fn handle_retain(lib: &Library, handle: u64) -> Result<(), i32> {
    let Some(_active) = lib.enter() else {
        return Err(set_last_error(
            RC_ERR_NOT_INITIALIZED,
            "not_initialized",
            "the library is shutting down",
        ));
    };
    match lib.handles.retain(handle) {
        Ok(true) => Ok(()),
        Ok(false) => Err(set_last_error(
            RC_UNKNOWN_HANDLE,
            "stale_handle",
            format!("unknown or released handle {handle:#x}"),
        )),
        Err(e) => Err(set_last_error(RC_ERR_INTERNAL, "internal", e)),
    }
}

pub fn handle_kind(lib: &Library, handle: u64) -> Result<u8, i32> {
    on_guest(lib, |worker| {
        let val = resolve_live(lib, unsafe { &*worker }, handle)?;
        handle_kind_of_value(val).ok_or_else(|| {
            set_last_error(
                RC_ERR_INVALID_OPERATION,
                "invalid_operation",
                "handle does not refer to a handle-bearing heap object",
            )
        })
    })
}

pub fn handle_type_id(lib: &Library, handle: u64) -> Result<u32, i32> {
    on_guest(lib, |worker| {
        let val = resolve_live(lib, unsafe { &*worker }, handle)?;
        Ok(handle_type_id_of_value(&lib.program, val))
    })
}

/// Retrieves the Borsh-encoded `RealizedTy<WireHead>` for any live strong handle.
pub fn handle_type(lib: &Library, handle: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let w = unsafe { &*worker };
        let val = resolve_live(lib, w, handle)?;
        let (_rtid, wire_bytes) = lib
            .realized_types
            .intern_value_and_bytes(w, &lib.program, val)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "internal", e))?;
        Ok(OutputPayload {
            bytes: wire_bytes.to_vec(),
            holds: Vec::new(),
        })
    })
}

/// Lock-only lookup of a session-interned Borsh `RealizedTy<WireHead>` by `realized_type_id`.
/// Never enters `on_guest` and never blocks on STW GC.
pub fn realized_type(lib: &Library, realized_type_id: u32) -> Result<OutputPayload, i32> {
    let Some(_active) = lib.enter() else {
        return Err(set_last_error(
            RC_ERR_NOT_INITIALIZED,
            "not_initialized",
            "the library is shutting down",
        ));
    };
    let Some(wire_bytes) = lib.realized_types.get_bytes(realized_type_id) else {
        return Err(set_last_error(
            RC_ERR_INVALID_ARGUMENT,
            "invalid_argument",
            format!("unknown realized_type_id {realized_type_id}"),
        ));
    };
    Ok(OutputPayload {
        bytes: wire_bytes.to_vec(),
        holds: Vec::new(),
    })
}

pub fn handle_same(lib: &Library, a: u64, b: u64) -> Result<bool, i32> {
    let Some(_active) = lib.enter() else {
        return Err(set_last_error(
            RC_ERR_NOT_INITIALIZED,
            "not_initialized",
            "the library is shutting down",
        ));
    };
    lib.handles.same(a, b).ok_or_else(|| {
        set_last_error(
            RC_UNKNOWN_HANDLE,
            "stale_handle",
            format!("unknown or released handle ({a:#x}, {b:#x})"),
        )
    })
}

pub fn handle_downgrade(lib: &Library, handle: u64) -> Result<u64, i32> {
    on_guest(lib, |worker| {
        let w = unsafe { &mut *worker };
        match lib.handles.downgrade_on_worker(w, handle) {
            Ok(Some(weak)) => Ok(weak),
            Ok(None) => Err(set_last_error(
                RC_UNKNOWN_HANDLE,
                "stale_handle",
                format!("unknown or released handle {handle:#x}"),
            )),
            Err(e) => Err(set_last_error(RC_ERR_INTERNAL, "internal", e)),
        }
    })
}

pub fn handle_upgrade(lib: &Library, weak: u64) -> Result<Option<u64>, i32> {
    on_guest(lib, |worker| {
        let w = unsafe { &mut *worker };
        match lib.handles.upgrade_on_worker(w, weak) {
            Ok(UpgradeResult::Live(strong)) => Ok(Some(strong)),
            Ok(UpgradeResult::Collected) => Ok(None),
            Ok(UpgradeResult::Unknown) => Err(set_last_error(
                RC_UNKNOWN_HANDLE,
                "stale_handle",
                format!("unknown or released weak handle {weak:#x}"),
            )),
            Err(e) => Err(set_last_error(RC_ERR_INTERNAL, "internal", e)),
        }
    })
}

pub fn handle_is_type(lib: &Library, handle: u64, type_json: &[u8]) -> Result<bool, i32> {
    let json: serde_json::Value = serde_json::from_slice(type_json).map_err(|e| {
        set_last_error(
            RC_ERR_INVALID_ARGUMENT,
            "invalid_argument",
            format!("invalid type JSON: {e}"),
        )
    })?;
    let ty = lib.program.ty_from_describe(&json).map_err(|e| {
        set_last_error(
            RC_ERR_INVALID_ARGUMENT,
            "invalid_argument",
            format!("invalid type descriptor: {e}"),
        )
    })?;
    let Some(realized) = lib.program.realized(&ty) else {
        return Err(set_last_error(
            RC_ERR_INVALID_ARGUMENT,
            "invalid_argument",
            "type descriptor cannot be realized at run time",
        ));
    };
    on_guest(lib, |worker| {
        let w = unsafe { &mut *worker };
        let val = resolve_live(lib, w, handle)?;
        let mark = w.root_mark();
        let r = w.push_root(val);
        let t = w.alloc_type(None, realized);
        let live_v = w.get_root(r);
        let ok = unsafe {
            bex2_runtime::ops::is_type(
                w,
                live_v,
                t.addr().as_ptr().cast::<bex2_heap_types::TypeObject>(),
            )
        };
        w.pop_roots_to(mark);
        Ok(ok)
    })
}

pub fn handle_weak_release(lib: &Library, weak: u64) -> i32 {
    // Lock-only and does not touch thread-local `LAST_ERROR`: safe to call from
    // host GC finalizers without entering Guest / STW GC or clobbering main-thread errors.
    if lib.handles.weak_release(weak) {
        RC_OK
    } else {
        RC_UNKNOWN_HANDLE
    }
}

const MAX_REPR_DEPTH: usize = 8;
const MAX_REPR_ITEMS: usize = 32;
const MAX_REPR_NODES: usize = 256;
const MAX_REPR_BYTES: usize = 64 * 1024;

/// Traversal-wide node and output-byte budget for [`format_repr`].
struct ReprBudget {
    remaining_nodes: usize,
    out: String,
    truncated: bool,
}

impl ReprBudget {
    fn new() -> Self {
        Self {
            remaining_nodes: MAX_REPR_NODES,
            out: String::new(),
            truncated: false,
        }
    }

    #[inline]
    fn is_truncated(&self) -> bool {
        self.truncated || self.out.len() >= MAX_REPR_BYTES
    }

    #[inline]
    fn is_exhausted(&self) -> bool {
        self.is_truncated() || self.remaining_nodes == 0
    }

    #[inline]
    fn take_node(&mut self) -> bool {
        if self.is_exhausted() {
            return false;
        }
        self.remaining_nodes -= 1;
        true
    }

    fn push_str(&mut self, s: &str) {
        if self.truncated {
            return;
        }
        let rem = MAX_REPR_BYTES.saturating_sub(self.out.len());
        if s.len() <= rem {
            self.out.push_str(s);
            return;
        }
        let mut end = rem;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        self.out.push_str(&s[..end]);
        self.out.push_str("...");
        self.truncated = true;
    }

    fn finish(self) -> String {
        self.out
    }
}

impl std::fmt::Write for ReprBudget {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.push_str(s);
        if self.truncated {
            Err(std::fmt::Error)
        } else {
            Ok(())
        }
    }
}

pub fn repr(lib: &Library, handle: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let val = resolve_live(lib, w.raw(), handle)?;
        let out = w.with_root_scope(|scope| {
            let r_val = scope.push(val);
            let mut ancestors = Vec::new();
            let mut budget = ReprBudget::new();
            format_repr(&lib.program, scope, r_val, 0, &mut ancestors, &mut budget);
            budget.finish()
        });
        Ok(OutputPayload {
            bytes: out.into_bytes(),
            holds: Vec::new(),
        })
    })
}

fn format_repr<'s>(
    program: &crate::program::Program,
    scope: &mut RootScope<'s, '_, '_>,
    r_val: Root<'s>,
    depth: usize,
    ancestors: &mut Vec<Root<'s>>,
    budget: &mut ReprBudget,
) {
    if !budget.take_node() {
        if !budget.is_truncated() {
            budget.push_str("...");
        }
        return;
    }
    let val = scope.get(r_val);
    if val.is_null() {
        budget.push_str("null");
        return;
    }
    if let Some(b) = val.as_boolean() {
        budget.push_str(if b { "true" } else { "false" });
        return;
    }
    if let Some(i) = val.as_int() {
        let _ = std::fmt::Write::write_fmt(budget, format_args!("{i}"));
        return;
    }
    if let Some(f) = val.as_float() {
        let _ = std::fmt::Write::write_fmt(budget, format_args!("{f}"));
        return;
    }
    let addr = value_as_raw_ptr(val) as usize;
    let is_cycle = ancestors
        .iter()
        .any(|&a| value_as_raw_ptr(scope.get(a)) as usize == addr);
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::String | ObjectLayout::SmallString | ObjectLayout::StringSlice) => {
            if let Some(s) = scope.worker().str(val) {
                let _ = std::fmt::Write::write_fmt(budget, format_args!("{s:?}"));
            } else {
                budget.push_str("<string>");
            }
        }
        Some(ObjectLayout::Bytes) => {
            let len = Worker::bytes_len(val).unwrap_or(0);
            let _ = std::fmt::Write::write_fmt(budget, format_args!("bytes(len={len})"));
        }
        Some(ObjectLayout::BigInt) => {
            if let Some(s) = scope.worker().format(val) {
                budget.push_str(&s);
                budget.push_str("n");
            } else {
                budget.push_str("<bigint>");
            }
        }
        Some(ObjectLayout::EnumVariant) => {
            let ev = value_as_raw_ptr(val).cast::<bex2_heap_types::EnumVariantObject>();
            let name = unsafe { &*(*ev).name };
            budget.push_str(name);
        }
        Some(ObjectLayout::Instance) => {
            let cls_opt = class_of(val);
            let cls_name = cls_opt
                .map(qualified_class_name)
                .unwrap_or_else(|| "Instance".to_string());
            if program.has_explicit_class_exports {
                match cls_opt.and_then(|c| program.class_id(c)) {
                    None => {
                        let _ = std::fmt::Write::write_fmt(
                            budget,
                            format_args!("<unexported {cls_name}>"),
                        );
                        return;
                    }
                    Some(tid)
                        if matches!(
                            program.type_def(tid).kind,
                            TypeKind::Class {
                                exported: false,
                                ..
                            }
                        ) =>
                    {
                        let _ = std::fmt::Write::write_fmt(
                            budget,
                            format_args!("<unexported {cls_name}>"),
                        );
                        return;
                    }
                    Some(tid)
                        if match &program.type_def(tid).kind {
                            TypeKind::Opaque => true,
                            TypeKind::Class {
                                fields,
                                constructible: false,
                                ..
                            } => fields.is_empty(),
                            _ => false,
                        } =>
                    {
                        let _ = std::fmt::Write::write_fmt(budget, format_args!("<{cls_name}>"));
                        return;
                    }
                    _ => {}
                }
            }
            if is_cycle {
                let _ = std::fmt::Write::write_fmt(budget, format_args!("{cls_name}(<cycle>)"));
                return;
            }
            if depth >= MAX_REPR_DEPTH || budget.is_exhausted() {
                let _ = std::fmt::Write::write_fmt(budget, format_args!("{cls_name}(...)"));
                return;
            }
            ancestors.push(r_val);
            budget.push_str(&cls_name);
            budget.push_str(" { ");
            if let Some(cls) = cls_opt {
                if program.has_explicit_class_exports
                    && let Some(tid) = program.class_id(cls)
                    && let TypeKind::Class { fields, .. } = &program.type_def(tid).kind
                {
                    let mut hit_budget = false;
                    for (i, f) in fields.iter().take(MAX_REPR_ITEMS).enumerate() {
                        if budget.is_exhausted() {
                            if !budget.is_truncated() {
                                if i > 0 {
                                    budget.push_str(", ");
                                }
                                budget.push_str("...");
                            }
                            hit_budget = true;
                            break;
                        }
                        if i > 0 {
                            budget.push_str(", ");
                        }
                        budget.push_str(&f.name);
                        budget.push_str(": ");
                        let live_inst = scope.get(r_val);
                        let fv =
                            Worker::instance_field(live_inst, f.slot_index).unwrap_or(Value::NULL);
                        let r_fv = scope.push(fv);
                        format_repr(program, scope, r_fv, depth + 1, ancestors, budget);
                    }
                    if !hit_budget && fields.len() > MAX_REPR_ITEMS {
                        budget.push_str(", ...");
                    }
                } else {
                    let fields = unsafe { cls.as_ref().fields() };
                    let mut hit_budget = false;
                    for (i, f) in fields.iter().take(MAX_REPR_ITEMS).enumerate() {
                        if budget.is_exhausted() {
                            if !budget.is_truncated() {
                                if i > 0 {
                                    budget.push_str(", ");
                                }
                                budget.push_str("...");
                            }
                            hit_budget = true;
                            break;
                        }
                        if i > 0 {
                            budget.push_str(", ");
                        }
                        budget.push_str(&f.name);
                        budget.push_str(": ");
                        let live_inst = scope.get(r_val);
                        let fv = Worker::instance_field(live_inst, i).unwrap_or(Value::NULL);
                        let r_fv = scope.push(fv);
                        format_repr(program, scope, r_fv, depth + 1, ancestors, budget);
                    }
                    if !hit_budget && fields.len() > MAX_REPR_ITEMS {
                        budget.push_str(", ...");
                    }
                }
            }
            budget.push_str(" }");
            ancestors.pop();
        }
        Some(ObjectLayout::RustInstance) => {
            let cls_name = class_of(val)
                .map(qualified_class_name)
                .unwrap_or_else(|| "Opaque".to_string());
            let _ = std::fmt::Write::write_fmt(budget, format_args!("<{cls_name}>"));
        }
        Some(ObjectLayout::Array) => {
            if is_cycle {
                budget.push_str("[<cycle>]");
                return;
            }
            if depth >= MAX_REPR_DEPTH || budget.is_exhausted() {
                budget.push_str("[...]");
                return;
            }
            ancestors.push(r_val);
            let limit = MAX_REPR_ITEMS.min(budget.remaining_nodes);
            let items = Worker::list_slice_values(val, 0, limit).unwrap_or_default();
            let total = Worker::list_len(val).unwrap_or(items.len());
            let item_roots: Vec<Root<'s>> = items.into_iter().map(|it| scope.push(it)).collect();
            budget.push_str("[");
            let mut shown = 0usize;
            let mut hit_budget = false;
            for (i, &r_it) in item_roots.iter().enumerate() {
                if budget.is_exhausted() {
                    if !budget.is_truncated() {
                        if i > 0 {
                            budget.push_str(", ");
                        }
                        budget.push_str("...");
                    }
                    hit_budget = true;
                    break;
                }
                if i > 0 {
                    budget.push_str(", ");
                }
                format_repr(program, scope, r_it, depth + 1, ancestors, budget);
                shown += 1;
            }
            if !hit_budget && total > shown {
                let _ = std::fmt::Write::write_fmt(
                    budget,
                    format_args!(", ... ({} more)", total - shown),
                );
            }
            budget.push_str("]");
            ancestors.pop();
        }
        Some(ObjectLayout::Map) => {
            if is_cycle {
                budget.push_str("{<cycle>}");
                return;
            }
            if depth >= MAX_REPR_DEPTH || budget.is_exhausted() {
                budget.push_str("{...}");
                return;
            }
            ancestors.push(r_val);
            // `map_entries` may poll a GC safepoint; `r_val` and all `ancestors` are rooted.
            let live_map = scope.get(r_val);
            let entries = scope.worker().map_entries(live_map).unwrap_or_default();
            let total = entries.len();
            let limit = MAX_REPR_ITEMS.min(budget.remaining_nodes);
            let entry_roots: Vec<(Root<'s>, Root<'s>)> = entries
                .into_iter()
                .take(limit)
                .map(|(k, v)| (scope.push(k), scope.push(v)))
                .collect();
            budget.push_str("{");
            let mut shown = 0usize;
            let mut hit_budget = false;
            for (i, &(r_k, r_v)) in entry_roots.iter().enumerate() {
                if budget.is_exhausted() {
                    if !budget.is_truncated() {
                        if i > 0 {
                            budget.push_str(", ");
                        }
                        budget.push_str("...");
                    }
                    hit_budget = true;
                    break;
                }
                if i > 0 {
                    budget.push_str(", ");
                }
                format_repr(program, scope, r_k, depth + 1, ancestors, budget);
                if budget.is_truncated() {
                    hit_budget = true;
                    break;
                }
                budget.push_str(": ");
                format_repr(program, scope, r_v, depth + 1, ancestors, budget);
                shown += 1;
            }
            if !hit_budget && total > shown {
                let _ = std::fmt::Write::write_fmt(
                    budget,
                    format_args!(", ... ({} more)", total - shown),
                );
            }
            budget.push_str("}");
            ancestors.pop();
        }
        Some(ObjectLayout::Tuple) => {
            if is_cycle {
                budget.push_str("(<cycle>)");
                return;
            }
            if depth >= MAX_REPR_DEPTH || budget.is_exhausted() {
                budget.push_str("(...)");
                return;
            }
            ancestors.push(r_val);
            let len = Worker::tuple_len(val).unwrap_or(0);
            budget.push_str("(");
            let mut hit_budget = false;
            for i in 0..len.min(MAX_REPR_ITEMS) {
                if budget.is_exhausted() {
                    if !budget.is_truncated() {
                        if i > 0 {
                            budget.push_str(", ");
                        }
                        budget.push_str("...");
                    }
                    hit_budget = true;
                    break;
                }
                if i > 0 {
                    budget.push_str(", ");
                }
                let live_tup = scope.get(r_val);
                let item = Worker::tuple_get(live_tup, i).unwrap_or(Value::NULL);
                let r_it = scope.push(item);
                format_repr(program, scope, r_it, depth + 1, ancestors, budget);
            }
            if !hit_budget && len > MAX_REPR_ITEMS {
                budget.push_str(", ...");
            }
            budget.push_str(")");
            ancestors.pop();
        }
        Some(
            ObjectLayout::Closure
            | ObjectLayout::BoundMethod
            | ObjectLayout::RawFunction
            | ObjectLayout::RealizedFunction
            | ObjectLayout::HostClosure,
        ) => budget.push_str("<function>"),
        Some(ObjectLayout::Future) => budget.push_str("<future>"),
        Some(ObjectLayout::Type) => {
            let realized = unsafe { &(*value_as_raw_ptr(val).cast::<TypeObject>()).ty };
            let _ = std::fmt::Write::write_fmt(budget, format_args!("<type {realized}>"));
        }
        _ => budget.push_str("<object>"),
    }
}

// ============================================================================
// Futures (S8)
// ============================================================================

pub fn future_cancel(lib: &Library, handle: u64) -> Result<bool, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let val = resolve_live(lib, w.raw(), handle)?;
        w.cancel_future(val).ok_or_else(|| {
            set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle does not name a future",
            )
        })
    })
}

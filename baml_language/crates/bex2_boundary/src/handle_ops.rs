//! Bridge3 live handle operations over `bex2_heap` via pooled [`bex2_embed::inline::Guest`]
//! mutators and [`bex2_embed::heap::Worker`] / [`bex2_embed::heap::RootScope`].
//!
//! Soundness invariants enforced here:
//! - Every op acquires `lib.enter()` so `Library::stop()` drains all in-flight handle ops
//!   before tearing down the engine (H5).
//! - Every multi-step worker op uses `Worker::with_root_scope` (RAII root cleanup, H4).
//! - Every handle insertion uses `HandleTable::issue_on_worker` so GC root registration
//!   cannot be forgotten (H5).
//! - `downgrade` and `upgrade` run inside `on_guest_blocking` so they cannot race with
//!   STW GC between `visit_roots` and `visit_weak_roots`, and `upgrade` deduplicates
//!   through `by_addr` (H2).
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
    handles::{Accepted, Origin, UpgradeResult},
    hostvalue::HostValueHold,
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
pub const RC_ERR_CYCLE: i32 = -8;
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

fn resolve_live(lib: &Library, handle: u64) -> Result<(Value, Origin), i32> {
    lib.handles.resolve(handle, Accepted::NOW).ok_or_else(|| {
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

/// Validates that `val` is a concrete `InstanceObject` matching `expected_type_id`,
/// returning its resolved field `Ty` (with generic type arguments substituted if any).
/// When `strict_generic_args` is `true` (used by `field_set`), any unrepresentable
/// generic type argument is rejected rather than falling back to `Ty::Unknown`.
fn validate_instance_field(
    lib: &Library,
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
    let RuntimeType::Class(want_cls) = def.runtime else {
        return Err(set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            format!("type `{}` is not a class", def.qualified_name),
        ));
    };
    let TypeKind::Class { fields } = &def.kind else {
        return Err(set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            format!("type `{}` does not expose fields", def.qualified_name),
        ));
    };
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
    if actual_cls != want_cls {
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
    let fty = if def.type_params > 0 {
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
        substitute(&field.ty, &targs)
    } else {
        field.ty.clone()
    };
    Ok((fty, idx))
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
    if !matches!(def.kind, TypeKind::Class { .. }) {
        return Err(set_last_error(
            RC_ERR_INVALID_OPERATION,
            "invalid_operation",
            format!(
                "type `{}` cannot be allocated via baml_lib_alloc",
                def.qualified_name
            ),
        ));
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
            call: 0,
            at: Accepted::NOW,
        };
        let val = decode_alloc_slots(&inputs, &mut cx, ty, bytes)
            .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?;
        if handle_kind_of_value(val).is_none() {
            return Err(set_last_error(
                RC_ERR_INVALID_OPERATION,
                "invalid_operation",
                "allocated value is not a handle-bearing heap object",
            ));
        }
        lib.handles
            .issue_on_worker(cx.worker(), val, Origin::Typed(ty.clone()))
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "internal", e))
    })
}

/// Reads all fields of a class instance in one FFI call as `u32 count` +
/// `count` flat Format v7 slots. Pass `expected_type_id == u32::MAX` to accept
/// any listed class instance.
pub fn instance_fields(
    lib: &Library,
    handle: u64,
    expected_type_id: u32,
) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        lib.handles.attach_from_worker(unsafe { &mut *worker });
        let (val, _) = resolve_live(lib, handle)?;
        if unsafe { value_layout(val) } != Some(ObjectLayout::Instance) {
            return Err(set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle does not name a class instance",
            ));
        }
        let Some(actual_cls) = class_of(val) else {
            return Err(set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle has no runtime class",
            ));
        };
        let type_id = if expected_type_id == u32::MAX {
            lib.program.class_id(actual_cls).ok_or_else(|| {
                set_last_error(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    format!(
                        "unlisted class `{}` has no exported field layout",
                        qualified_class_name(actual_cls)
                    ),
                )
            })?
        } else {
            if (expected_type_id as usize) >= lib.program.types.len() {
                return Err(set_last_error(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    format!("unknown expected_type_id {expected_type_id}"),
                ));
            }
            let def = lib.program.type_def(expected_type_id);
            let RuntimeType::Class(want_cls) = def.runtime else {
                return Err(set_last_error(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    format!("type `{}` is not a class", def.qualified_name),
                ));
            };
            if actual_cls != want_cls {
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
            expected_type_id
        };
        let def = lib.program.type_def(type_id);
        let TypeKind::Class { fields } = &def.kind else {
            return Err(set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                format!("type `{}` does not expose fields", def.qualified_name),
            ));
        };
        let targs: Vec<Ty> = if def.type_params > 0 {
            (0..def.type_params as usize)
                .map(|i| {
                    Worker::instance_type_arg(val, i)
                        .and_then(Worker::value_as_type)
                        .and_then(|tp| type_from_type_ref_opt(lib, tp))
                        .unwrap_or(Ty::Unknown)
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut items = Vec::with_capacity(fields.len());
        for (i, f) in fields.iter().enumerate() {
            let fv = Worker::instance_field(val, i).unwrap_or(Value::NULL);
            let fty = if targs.is_empty() {
                f.ty.clone()
            } else {
                substitute(&f.ty, &targs)
            };
            items.push((fv, Some(fty)));
        }
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_typed_seq_held(&items, &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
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
        lib.handles.attach_from_worker(unsafe { &mut *worker });
        let (val, _) = resolve_live(lib, handle)?;
        let (fty, idx) = validate_instance_field(lib, val, expected_type_id, field_idx, false)?;
        let field_val = Worker::instance_field(val, idx).ok_or_else(|| {
            set_last_error(
                RC_ERR_FIELD_NOT_FOUND,
                "field_not_found",
                format!("field index {field_idx} unreadable"),
            )
        })?;
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_value_held(field_val, Some(&fty), &mut out)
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
        lib.handles.attach_from_worker(w.raw_mut());
        w.with_root_scope(|scope| {
            let (val, _) = resolve_live(lib, handle)?;
            let (fty, idx) = validate_instance_field(lib, val, expected_type_id, field_idx, true)?;
            let r_obj = scope.push(val);
            let new_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call: 0,
                    at: Accepted::NOW,
                };
                decode_slot_value(&inputs, &mut cx, &fty, bytes)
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
            Ok(())
        })
    })
}

// ============================================================================
// Lists
// ============================================================================

fn expect_list_raw(lib: &Library, handle: u64) -> Result<(Value, TypeRef), i32> {
    let (val, _) = resolve_live(lib, handle)?;
    let Some(elem_tp) = Worker::list_elem_type(val) else {
        return Err(set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            "handle does not name a list",
        ));
    };
    Ok((val, elem_tp))
}

fn expect_list_read(lib: &Library, handle: u64) -> Result<(Value, Option<Ty>), i32> {
    let (val, elem_tp) = expect_list_raw(lib, handle)?;
    Ok((val, type_from_type_ref_opt(lib, elem_tp)))
}

fn expect_list_write(lib: &Library, handle: u64) -> Result<(Value, Ty, TypeRef), i32> {
    let (val, elem_tp) = expect_list_raw(lib, handle)?;
    let elem_ty = type_from_type_ref_strict(lib, elem_tp, "list element write")?;
    Ok((val, elem_ty, elem_tp))
}

pub fn list_len(lib: &Library, handle: u64) -> Result<u64, i32> {
    on_guest(lib, |_| {
        let (val, _) = expect_list_raw(lib, handle)?;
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
        lib.handles.attach_from_worker(unsafe { &mut *worker });
        let (val, elem_ty) = expect_list_read(lib, handle)?;
        let len = Worker::list_len(val).unwrap_or(0);
        let idx = usize::try_from(index).unwrap_or(usize::MAX);
        let Some(elem) = Worker::list_get(val, idx) else {
            return Err(set_last_error(
                RC_ERR_INDEX_OUT_OF_BOUNDS,
                "index_out_of_bounds",
                format!("list index {index} out of bounds for length {len}"),
            ));
        };
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_value_held(elem, elem_ty.as_ref(), &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

pub fn list_set(lib: &Library, handle: u64, index: u64, bytes: &[u8]) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        lib.handles.attach_from_worker(w.raw_mut());
        w.with_root_scope(|scope| {
            let (val, elem_ty, _) = expect_list_write(lib, handle)?;
            let r_arr = scope.push(val);
            let elem_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call: 0,
                    at: Accepted::NOW,
                };
                decode_slot_value(&inputs, &mut cx, &elem_ty, bytes)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let r_elem = scope.push(elem_val);
            let live_arr = scope.get(r_arr);
            let live_elem = scope.get(r_elem);
            if let Some(elem_tp) = Worker::list_elem_type(live_arr)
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
                })
        })
    })
}

pub fn list_insert(lib: &Library, handle: u64, index: u64, bytes: &[u8]) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        lib.handles.attach_from_worker(w.raw_mut());
        w.with_root_scope(|scope| {
            let (val, elem_ty, _) = expect_list_write(lib, handle)?;
            let r_arr = scope.push(val);
            let elem_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call: 0,
                    at: Accepted::NOW,
                };
                decode_slot_value(&inputs, &mut cx, &elem_ty, bytes)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let r_elem = scope.push(elem_val);
            let live_arr = scope.get(r_arr);
            let live_elem = scope.get(r_elem);
            if let Some(elem_tp) = Worker::list_elem_type(live_arr)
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
                })
        })
    })
}

pub fn list_push(lib: &Library, handle: u64, bytes: &[u8]) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        lib.handles.attach_from_worker(w.raw_mut());
        w.with_root_scope(|scope| {
            let (val, elem_ty, _) = expect_list_write(lib, handle)?;
            let r_arr = scope.push(val);
            let elem_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call: 0,
                    at: Accepted::NOW,
                };
                decode_slot_value(&inputs, &mut cx, &elem_ty, bytes)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let r_elem = scope.push(elem_val);
            let live_arr = scope.get(r_arr);
            let live_elem = scope.get(r_elem);
            if let Some(elem_tp) = Worker::list_elem_type(live_arr)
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
            Ok(())
        })
    })
}

pub fn list_pop(lib: &Library, handle: u64) -> Result<Option<OutputPayload>, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        lib.handles.attach_from_worker(w.raw_mut());
        let (val, elem_ty) = expect_list_read(lib, handle)?;
        let popped = match w.list_pop(val) {
            Some(Some(v)) => v,
            Some(None) => return Ok(None),
            None => {
                return Err(set_last_error(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    "handle is not a list",
                ));
            }
        };
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_value_held(popped, elem_ty.as_ref(), &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(Some(OutputPayload { bytes: out, holds }))
    })
}

pub fn list_remove(lib: &Library, handle: u64, index: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        lib.handles.attach_from_worker(w.raw_mut());
        let (val, elem_ty) = expect_list_read(lib, handle)?;
        let idx = usize::try_from(index).unwrap_or(usize::MAX);
        let removed = w.list_remove(val, idx).map_err(|len| {
            set_last_error(
                RC_ERR_INDEX_OUT_OF_BOUNDS,
                "index_out_of_bounds",
                format!("list remove index {index} out of bounds for length {len}"),
            )
        })?;
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_value_held(removed, elem_ty.as_ref(), &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

pub fn list_slice(lib: &Library, handle: u64, start: u64, end: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        lib.handles.attach_from_worker(unsafe { &mut *worker });
        let (val, elem_ty) = expect_list_read(lib, handle)?;
        let s = usize::try_from(start).unwrap_or(usize::MAX);
        let e = usize::try_from(end).unwrap_or(usize::MAX);
        let items = Worker::list_slice_values(val, s, e).ok_or_else(|| {
            set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a list",
            )
        })?;
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_values_seq_held(&items, elem_ty.as_ref(), &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

pub fn list_clear(lib: &Library, handle: u64) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let (val, _) = expect_list_raw(lib, handle)?;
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

fn expect_map_raw(lib: &Library, handle: u64) -> Result<(Value, TypeRef, TypeRef), i32> {
    let (val, _) = resolve_live(lib, handle)?;
    let Some((kt, vt)) = Worker::map_types(val) else {
        return Err(set_last_error(
            RC_ERR_TYPE_MISMATCH,
            "type_mismatch",
            "handle does not name a map",
        ));
    };
    Ok((val, kt, vt))
}

fn expect_map_read(lib: &Library, handle: u64) -> Result<(Value, Option<Ty>, Option<Ty>), i32> {
    let (val, kt, vt) = expect_map_raw(lib, handle)?;
    Ok((
        val,
        type_from_type_ref_opt(lib, kt),
        type_from_type_ref_opt(lib, vt),
    ))
}

fn expect_map_key(lib: &Library, handle: u64) -> Result<(Value, Ty, Option<Ty>), i32> {
    let (val, kt, vt) = expect_map_raw(lib, handle)?;
    let key_ty = type_from_type_ref_strict(lib, kt, "map key lookup")?;
    Ok((val, key_ty, type_from_type_ref_opt(lib, vt)))
}

fn expect_map_write(lib: &Library, handle: u64) -> Result<(Value, Ty, Ty), i32> {
    let (val, kt, vt) = expect_map_raw(lib, handle)?;
    let key_ty = type_from_type_ref_strict(lib, kt, "map key write")?;
    let val_ty = type_from_type_ref_strict(lib, vt, "map value write")?;
    Ok((val, key_ty, val_ty))
}

pub fn map_len(lib: &Library, handle: u64) -> Result<u64, i32> {
    on_guest(lib, |_| {
        let (val, _, _) = expect_map_raw(lib, handle)?;
        let len = Worker::map_len(val).ok_or_else(|| {
            set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", "handle is not a map")
        })?;
        Ok(len as u64)
    })
}

pub fn map_has(lib: &Library, handle: u64, key_bytes: &[u8]) -> Result<bool, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        lib.handles.attach_from_worker(w.raw_mut());
        w.with_root_scope(|scope| {
            let (val, key_ty, _) = expect_map_key(lib, handle)?;
            let r_map = scope.push(val);
            let key_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call: 0,
                    at: Accepted::NOW,
                };
                decode_slot_value(&inputs, &mut cx, &key_ty, key_bytes)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let live_map = scope.get(r_map);
            scope
                .worker()
                .map_has(live_map, key_val)
                .map_err(|e| set_last_error(RC_ERR_INVALID_OPERATION, "map_error", e))
        })
    })
}

pub fn map_get(lib: &Library, handle: u64, key_bytes: &[u8]) -> Result<Option<OutputPayload>, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        lib.handles.attach_from_worker(w.raw_mut());
        w.with_root_scope(|scope| {
            let (val, key_ty, val_ty) = expect_map_key(lib, handle)?;
            let r_map = scope.push(val);
            let key_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call: 0,
                    at: Accepted::NOW,
                };
                decode_slot_value(&inputs, &mut cx, &key_ty, key_bytes)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let live_map = scope.get(r_map);
            let opt = scope
                .worker()
                .map_get_opt(live_map, key_val)
                .map_err(|e| set_last_error(RC_ERR_INVALID_OPERATION, "map_error", e))?;
            let Some(found_val) = opt else {
                return Ok(None);
            };
            let enc = Encoder {
                program: &lib.program,
                handles: &lib.handles,
            };
            let mut out = Vec::new();
            let holds = enc
                .ref_value_held(found_val, val_ty.as_ref(), &mut out)
                .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
            Ok(Some(OutputPayload { bytes: out, holds }))
        })
    })
}

pub fn map_set(lib: &Library, handle: u64, key_bytes: &[u8], val_bytes: &[u8]) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        lib.handles.attach_from_worker(w.raw_mut());
        w.with_root_scope(|scope| {
            let (val, key_ty, val_ty) = expect_map_write(lib, handle)?;
            let r_map = scope.push(val);
            let key_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call: 0,
                    at: Accepted::NOW,
                };
                decode_slot_value(&inputs, &mut cx, &key_ty, key_bytes)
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
                    call: 0,
                    at: Accepted::NOW,
                };
                decode_slot_value(&inputs, &mut cx, &val_ty, val_bytes)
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
                if !scope.worker().is_type(live_val, vt) {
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
                return Err(set_last_error(
                    RC_ERR_TYPE_MISMATCH,
                    "type_mismatch",
                    "handle is not a map",
                ));
            }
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
        lib.handles.attach_from_worker(w.raw_mut());
        w.with_root_scope(|scope| {
            let (val, key_ty, val_ty) = expect_map_key(lib, handle)?;
            let r_map = scope.push(val);
            let key_val = {
                let mut cx = Cx {
                    worker: std::ptr::from_mut::<OSWorker>(scope.worker().raw_mut()),
                };
                let inputs = Inputs {
                    program: &lib.program,
                    handles: &lib.handles,
                    call: 0,
                    at: Accepted::NOW,
                };
                decode_slot_value(&inputs, &mut cx, &key_ty, key_bytes)
                    .map_err(|e| set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", e))?
            };
            let live_map = scope.get(r_map);
            let opt = scope
                .worker()
                .map_remove_opt(live_map, key_val)
                .map_err(|e| set_last_error(RC_ERR_INVALID_OPERATION, "map_error", e))?;
            let Some(removed_val) = opt else {
                return Ok(None);
            };
            let enc = Encoder {
                program: &lib.program,
                handles: &lib.handles,
            };
            let mut out = Vec::new();
            let holds = enc
                .ref_value_held(removed_val, val_ty.as_ref(), &mut out)
                .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
            Ok(Some(OutputPayload { bytes: out, holds }))
        })
    })
}

pub fn map_keys(lib: &Library, handle: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        lib.handles.attach_from_worker(w.raw_mut());
        let (val, _, _) = expect_map_raw(lib, handle)?;
        // `Worker::map_entries` roots `val` and polls safepoints on seqlock retries (H4).
        let entries = w.map_entries(val).ok_or_else(|| {
            set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", "handle is not a map")
        })?;
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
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
        lib.handles.attach_from_worker(w.raw_mut());
        let (val, _, val_ty) = expect_map_read(lib, handle)?;
        // `Worker::map_entries` roots `val` and polls safepoints on seqlock retries (H4).
        let entries = w.map_entries(val).ok_or_else(|| {
            set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", "handle is not a map")
        })?;
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
        };
        let mut out = Vec::new();
        let holds = enc
            .map_entries_ref_held(&entries, val_ty.as_ref(), &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

pub fn map_clear(lib: &Library, handle: u64) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let (val, _, _) = expect_map_raw(lib, handle)?;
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
// Bytes (H4: CoW-safe writes)
// ============================================================================

pub fn bytes_alloc(lib: &Library, data: &[u8]) -> Result<u64, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let val = w.raw_mut().alloc_bytes_val(data);
        lib.handles
            .issue_on_worker(w.raw_mut(), val, Origin::Typed(Ty::Bytes))
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "internal", e))
    })
}

pub fn bytes_len(lib: &Library, handle: u64) -> Result<u64, i32> {
    on_guest(lib, |_| {
        let (val, _) = resolve_live(lib, handle)?;
        let len = Worker::bytes_len(val).ok_or_else(|| {
            set_last_error(RC_ERR_TYPE_MISMATCH, "type_mismatch", "handle is not bytes")
        })?;
        Ok(len as u64)
    })
}

pub fn bytes_read_at(
    lib: &Library,
    handle: u64,
    offset: u64,
    dst: &mut [u8],
) -> Result<usize, i32> {
    on_guest(lib, |_| {
        let (val, _) = resolve_live(lib, handle)?;
        if Worker::bytes_len(val).is_none() {
            return Err(set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not bytes",
            ));
        }
        let off = usize::try_from(offset).unwrap_or(usize::MAX);
        Worker::bytes_read_at(val, off, dst).map_err(|len| {
            set_last_error(
                RC_ERR_INDEX_OUT_OF_BOUNDS,
                "index_out_of_bounds",
                format!("bytes offset {offset} out of bounds for length {len}"),
            )
        })
    })
}

pub fn bytes_write_at(lib: &Library, handle: u64, offset: u64, data: &[u8]) -> Result<(), i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let (val, _) = resolve_live(lib, handle)?;
        if Worker::bytes_len(val).is_none() {
            return Err(set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not bytes",
            ));
        }
        let off = usize::try_from(offset).unwrap_or(usize::MAX);
        w.bytes_write_at(val, off, data).map_err(|len| {
            set_last_error(
                RC_ERR_INDEX_OUT_OF_BOUNDS,
                "index_out_of_bounds",
                format!(
                    "bytes write range {}..{} out of bounds for length {len}",
                    offset,
                    offset.saturating_add(data.len() as u64)
                ),
            )
        })
    })
}

// ============================================================================
// Strings (SmallStringObject, StringObject, StringSliceObject)
// ============================================================================

pub fn string_alloc(lib: &Library, utf8: &[u8]) -> Result<u64, i32> {
    let s = std::str::from_utf8(utf8).map_err(|e| {
        set_last_error(
            RC_ERR_INVALID_ARGUMENT,
            "invalid_argument",
            format!("invalid UTF-8: {e}"),
        )
    })?;
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let val = w.raw_mut().alloc_string_val(s);
        lib.handles
            .issue_on_worker(w.raw_mut(), val, Origin::Typed(Ty::String))
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "internal", e))
    })
}

pub fn string_len(lib: &Library, handle: u64) -> Result<u64, i32> {
    on_guest(lib, |_| {
        let (val, _) = resolve_live(lib, handle)?;
        let len = Worker::string_len(val).ok_or_else(|| {
            set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a string",
            )
        })?;
        Ok(len as u64)
    })
}

pub fn string_read_utf8(lib: &Library, handle: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |_| {
        let (val, _) = resolve_live(lib, handle)?;
        let bytes = Worker::string_read_utf8(val).ok_or_else(|| {
            set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a string",
            )
        })?;
        Ok(OutputPayload {
            bytes,
            holds: Vec::new(),
        })
    })
}

// ============================================================================
// BigInts (H5: issue_on_worker guarantees attach_from_worker)
// ============================================================================

pub fn bigint_from_words(lib: &Library, negative: bool, le_mag: &[u8]) -> Result<u64, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let val = w.alloc_bigint(negative, le_mag);
        lib.handles
            .issue_on_worker(w.raw_mut(), val, Origin::Typed(Ty::Bigint))
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "internal", e))
    })
}

pub fn bigint_to_words(lib: &Library, handle: u64) -> Result<(bool, OutputPayload), i32> {
    on_guest(lib, |_| {
        let (val, _) = resolve_live(lib, handle)?;
        let Some((neg, mag)) = Worker::bigint_le(val) else {
            return Err(set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a bigint",
            ));
        };
        Ok((
            neg,
            OutputPayload {
                bytes: mag,
                holds: Vec::new(),
            },
        ))
    })
}

// ============================================================================
// Tuples
// ============================================================================

pub fn tuple_len(lib: &Library, handle: u64) -> Result<u64, i32> {
    on_guest(lib, |_| {
        let (val, _) = resolve_live(lib, handle)?;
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
        lib.handles.attach_from_worker(unsafe { &mut *worker });
        let (val, _) = resolve_live(lib, handle)?;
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
        let elem_ty = Worker::tuple_elem_types(val)
            .and_then(|ts| ts.get(idx).copied())
            .and_then(|tp| type_from_type_ref_opt(lib, tp));
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_value_held(elem, elem_ty.as_ref(), &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

pub fn tuple_elements(lib: &Library, handle: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        lib.handles.attach_from_worker(unsafe { &mut *worker });
        let (val, _) = resolve_live(lib, handle)?;
        let Some(len) = Worker::tuple_len(val) else {
            return Err(set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle is not a tuple",
            ));
        };
        let tps = Worker::tuple_elem_types(val).unwrap_or_default();
        let mut items = Vec::with_capacity(len);
        for i in 0..len {
            let elem = Worker::tuple_get(val, i).unwrap_or(Value::NULL);
            let elem_ty = tps
                .get(i)
                .copied()
                .and_then(|tp| type_from_type_ref_opt(lib, tp));
            items.push((elem, elem_ty));
        }
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
        };
        let mut out = Vec::new();
        let holds = enc
            .ref_typed_seq_held(&items, &mut out)
            .map_err(|e| set_last_error(RC_ERR_INTERNAL, "encode_error", e))?;
        Ok(OutputPayload { bytes: out, holds })
    })
}

// ============================================================================
// Lifecycle, Identity, Weak Handles & Cycle-Safe Repr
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
    on_guest(lib, |_| {
        let (val, _) = resolve_live(lib, handle)?;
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
    on_guest(lib, |_| {
        let (val, _) = resolve_live(lib, handle)?;
        Ok(handle_type_id_of_value(&lib.program, val))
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

pub fn handle_weak_release(lib: &Library, weak: u64) -> i32 {
    // Lock-only and does not touch thread-local `LAST_ERROR`: safe to call from
    // host GC finalizers without entering Guest / STW GC or clobbering main-thread errors.
    if lib.handles.weak_release(weak) {
        RC_OK
    } else {
        RC_UNKNOWN_HANDLE
    }
}

pub fn repr(lib: &Library, handle: u64) -> Result<OutputPayload, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let (val, _) = resolve_live(lib, handle)?;
        let out = w.with_root_scope(|scope| {
            let r_val = scope.push(val);
            let mut ancestors = Vec::new();
            let mut out = String::new();
            format_repr(scope, r_val, 0, &mut ancestors, &mut out);
            out
        });
        Ok(OutputPayload {
            bytes: out.into_bytes(),
            holds: Vec::new(),
        })
    })
}

fn format_repr<'s>(
    scope: &mut RootScope<'s, '_, '_>,
    r_val: Root<'s>,
    depth: usize,
    ancestors: &mut Vec<Root<'s>>,
    out: &mut String,
) {
    const MAX_REPR_DEPTH: usize = 8;
    const MAX_REPR_ITEMS: usize = 32;
    let val = scope.get(r_val);
    if val.is_null() {
        out.push_str("null");
        return;
    }
    if let Some(b) = val.as_boolean() {
        out.push_str(if b { "true" } else { "false" });
        return;
    }
    if let Some(i) = val.as_int() {
        out.push_str(&i.to_string());
        return;
    }
    if let Some(f) = val.as_float() {
        out.push_str(&f.to_string());
        return;
    }
    let addr = value_as_raw_ptr(val) as usize;
    let is_cycle = ancestors
        .iter()
        .any(|&a| value_as_raw_ptr(scope.get(a)) as usize == addr);
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::String | ObjectLayout::SmallString | ObjectLayout::StringSlice) => {
            if let Some(s) = scope.worker().str(val) {
                out.push_str(&format!("{s:?}"));
            } else {
                out.push_str("<string>");
            }
        }
        Some(ObjectLayout::Bytes) => {
            let len = Worker::bytes_len(val).unwrap_or(0);
            out.push_str(&format!("bytes(len={len})"));
        }
        Some(ObjectLayout::BigInt) => {
            if let Some(s) = scope.worker().format(val) {
                out.push_str(&s);
                out.push('n');
            } else {
                out.push_str("<bigint>");
            }
        }
        Some(ObjectLayout::EnumVariant) => {
            let ev = value_as_raw_ptr(val).cast::<bex2_heap_types::EnumVariantObject>();
            let name = unsafe { &*(*ev).name };
            out.push_str(name);
        }
        Some(ObjectLayout::Instance) => {
            let cls_name = class_of(val)
                .map(qualified_class_name)
                .unwrap_or_else(|| "Instance".to_string());
            if is_cycle {
                out.push_str(&format!("{cls_name}(<cycle>)"));
                return;
            }
            if depth >= MAX_REPR_DEPTH {
                out.push_str(&format!("{cls_name}(...)"));
                return;
            }
            ancestors.push(r_val);
            out.push_str(&cls_name);
            out.push_str(" { ");
            if let Some(cls) = class_of(val) {
                let fields = unsafe { cls.as_ref().fields() };
                for (i, f) in fields.iter().take(MAX_REPR_ITEMS).enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&f.name);
                    out.push_str(": ");
                    let live_inst = scope.get(r_val);
                    let fv = Worker::instance_field(live_inst, i).unwrap_or(Value::NULL);
                    let r_fv = scope.push(fv);
                    format_repr(scope, r_fv, depth + 1, ancestors, out);
                }
                if fields.len() > MAX_REPR_ITEMS {
                    out.push_str(", ...");
                }
            }
            out.push_str(" }");
            ancestors.pop();
        }
        Some(ObjectLayout::RustInstance) => {
            let cls_name = class_of(val)
                .map(qualified_class_name)
                .unwrap_or_else(|| "Opaque".to_string());
            out.push_str(&format!("<{cls_name}>"));
        }
        Some(ObjectLayout::Array) => {
            if is_cycle {
                out.push_str("[<cycle>]");
                return;
            }
            if depth >= MAX_REPR_DEPTH {
                out.push_str("[...]");
                return;
            }
            ancestors.push(r_val);
            let items = Worker::list_slice_values(val, 0, MAX_REPR_ITEMS).unwrap_or_default();
            let total = Worker::list_len(val).unwrap_or(items.len());
            let item_roots: Vec<Root<'s>> = items.into_iter().map(|it| scope.push(it)).collect();
            out.push('[');
            for (i, &r_it) in item_roots.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                format_repr(scope, r_it, depth + 1, ancestors, out);
            }
            if total > item_roots.len() {
                out.push_str(&format!(", ... ({} more)", total - item_roots.len()));
            }
            out.push(']');
            ancestors.pop();
        }
        Some(ObjectLayout::Map) => {
            if is_cycle {
                out.push_str("{<cycle>}");
                return;
            }
            if depth >= MAX_REPR_DEPTH {
                out.push_str("{...}");
                return;
            }
            ancestors.push(r_val);
            // `map_entries` may poll a GC safepoint; `r_val` and all `ancestors` are rooted.
            let live_map = scope.get(r_val);
            let entries = scope.worker().map_entries(live_map).unwrap_or_default();
            let total = entries.len();
            let entry_roots: Vec<(Root<'s>, Root<'s>)> = entries
                .into_iter()
                .take(MAX_REPR_ITEMS)
                .map(|(k, v)| (scope.push(k), scope.push(v)))
                .collect();
            out.push('{');
            for (i, &(r_k, r_v)) in entry_roots.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                format_repr(scope, r_k, depth + 1, ancestors, out);
                out.push_str(": ");
                format_repr(scope, r_v, depth + 1, ancestors, out);
            }
            if total > entry_roots.len() {
                out.push_str(&format!(", ... ({} more)", total - entry_roots.len()));
            }
            out.push('}');
            ancestors.pop();
        }
        Some(ObjectLayout::Tuple) => {
            if is_cycle {
                out.push_str("(<cycle>)");
                return;
            }
            if depth >= MAX_REPR_DEPTH {
                out.push_str("(...)");
                return;
            }
            ancestors.push(r_val);
            let len = Worker::tuple_len(val).unwrap_or(0);
            out.push('(');
            for i in 0..len.min(MAX_REPR_ITEMS) {
                if i > 0 {
                    out.push_str(", ");
                }
                let live_tup = scope.get(r_val);
                let item = Worker::tuple_get(live_tup, i).unwrap_or(Value::NULL);
                let r_it = scope.push(item);
                format_repr(scope, r_it, depth + 1, ancestors, out);
            }
            out.push(')');
            ancestors.pop();
        }
        Some(
            ObjectLayout::Closure
            | ObjectLayout::BoundMethod
            | ObjectLayout::RawFunction
            | ObjectLayout::RealizedFunction
            | ObjectLayout::HostClosure,
        ) => out.push_str("<function>"),
        Some(ObjectLayout::Future) => out.push_str("<future>"),
        Some(ObjectLayout::Type) => {
            let realized = unsafe { &(*value_as_raw_ptr(val).cast::<TypeObject>()).ty };
            out.push_str(&format!("<type {realized}>"));
        }
        _ => out.push_str("<object>"),
    }
}

// ============================================================================
// Futures (S8)
// ============================================================================

pub fn future_cancel(lib: &Library, handle: u64) -> Result<bool, i32> {
    on_guest(lib, |worker| {
        let mut w = Worker::new(unsafe { &mut *worker });
        let (val, _) = resolve_live(lib, handle)?;
        w.cancel_future(val).ok_or_else(|| {
            set_last_error(
                RC_ERR_TYPE_MISMATCH,
                "type_mismatch",
                "handle does not name a future",
            )
        })
    })
}

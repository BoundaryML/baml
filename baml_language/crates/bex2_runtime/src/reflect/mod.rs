//! Native `reflect.*` runtime builtins over `bex2_heap_types` [`PackageArena`](bex2_heap_types::PackageArena)
//! objects, delegating all type equivalence, subtyping, canonicalization, and
//! JSON inhabitance directly to `baml_type`.

pub mod callable;
pub mod kinds;
pub mod package;
pub mod type_class;
pub(crate) mod type_context;

use std::ptr::NonNull;

use baml_type::{
    Freshness, FunctionParamMode, Literal, Name, RealizedFunctionParamTy, RealizedTy, Ty,
    normalize::TypeContext, type_kind::TypeKind,
};
use bex2_abi::{
    OSWorker, TAG_OBJ_TYPE, array_storage_data_ptr, instance_slots_ptr, tuple_data_ptr,
    value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    ArrayObject, BoundMethodObject, ClassObject, ClosureObject, EnumVariantObject,
    HostClosureObject, InstanceObject, MapObject, Object, ObjectLayout, RawFunctionObject,
    RealizedFunctionObject, RustInstanceObject, ThinPtr, TupleObject, TypeHead, TypeObject, Value,
};

use crate::{
    ops::{
        array_push, bigint_to_num, read_str, snapshot_array_len_and_storage,
        snapshot_map_entries_rooted,
    },
    reflect::type_context::RuntimeTypeContext,
    static_materialize::MaterializedProgram,
};

#[inline]
pub(crate) unsafe fn arg_at(argv: *const Value, idx: usize) -> Value {
    if argv.is_null() {
        Value::NULL
    } else {
        unsafe { *argv.add(idx) }
    }
}

#[inline]
pub(crate) fn read_string_arg(val: Value) -> Option<String> {
    unsafe { read_str(val) }.map(str::to_owned)
}

#[inline]
pub(crate) fn program_of(w: &OSWorker) -> Option<&'static MaterializedProgram> {
    let ptr = w.runtime().static_program().cast::<MaterializedProgram>();
    unsafe { ptr.as_ref() }
}

#[inline]
pub(crate) fn alloc_type_val(w: &mut OSWorker, ty: RealizedTy<TypeHead>) -> Value {
    let ptr = w.alloc_type(None, ty);
    unsafe { Value::object(TAG_OBJ_TYPE, ptr.cast::<Object>()) }
}

#[inline]
pub(crate) fn type_val_to_ptr(val: Value) -> Option<ThinPtr<TypeObject>> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::Type) {
        return None;
    }
    let raw = value_as_raw_ptr(val);
    NonNull::new(raw.cast::<()>()).map(|nn| unsafe { ThinPtr::<TypeObject>::from_addr(nn) })
}

#[inline]
pub(crate) fn read_type_ty(val: Value) -> Option<RealizedTy<TypeHead>> {
    let ptr = type_val_to_ptr(val)?;
    Some(unsafe { ptr.as_ref().ty.clone() })
}

#[inline]
pub(crate) fn alloc_instance_with_fields(
    w: &mut OSWorker,
    cls: ThinPtr<ClassObject>,
    type_args: &[Value],
    fields: &[Value],
) -> Value {
    let inst = unsafe { w.alloc_instance(cls, type_args, fields) };
    unsafe { bex2_heap::instance_to_value(inst) }
}

/// Maps a [`TypeKind`] to the class name inside the root of the `reflect` package.
pub(crate) const fn kind_class_name(kind: TypeKind) -> &'static str {
    match kind {
        TypeKind::Class => "Class",
        TypeKind::GenericClass => "GenericClass",
        TypeKind::Enum => "Enum",
        TypeKind::EnumVariant => "EnumVariant",
        TypeKind::Union => "Union",
        TypeKind::Literal => "Literal",
        TypeKind::Array => "Array",
        TypeKind::Map => "Map",
        TypeKind::Interface => "Interface",
        TypeKind::GenericInterface => "GenericInterface",
        TypeKind::Primitive => "Primitive",
        TypeKind::Function => "Function",
        TypeKind::Tuple => "Tuple",
        TypeKind::TypeAlias => "TypeAlias",
    }
}

/// Classify a native realized type into its reflection kind, consulting the
/// class/interface declarations to distinguish `Class` vs `GenericClass` and
/// `Interface` vs `GenericInterface`.
pub(crate) fn classify_native_type(ty: &RealizedTy<TypeHead>) -> TypeKind {
    baml_type::type_kind::classify_type_with(
        ty,
        |head| {
            type_context::as_class_ptr(*head)
                .map_or(0, |cls| usize::from(unsafe { *cls.as_ref().type_args() }))
        },
        |head| {
            type_context::as_interface_ptr(*head).map_or((0, 0), |iface| {
                let r = unsafe { iface.as_ref() };
                (
                    usize::from(*r.type_args()),
                    usize::from(*r.associated_types()),
                )
            })
        },
    )
}

/// Allocates an instance of `reflect.<Kind>` wrapping `ty_val` in its `_ty` slot.
pub(crate) fn alloc_kind_view(w: &mut OSWorker, kind: TypeKind, ty_val: Value) -> Value {
    let name = kind_class_name(kind);
    let cls = program_of(w)
        .and_then(|p| p.find_reflect_class("", name))
        .unwrap_or_else(|| panic!("reflect.{name} class missing from static metadata"));
    alloc_instance_with_fields(w, cls, &[], &[ty_val])
}

/// Throws a typed `baml.panics.UserPanic`.
pub(crate) fn throw_user_panic(w: &mut OSWorker, message: &str) {
    w.throw_panic(bex2_abi::RtPanic::UserPanic(message));
}

/// Throws `reflect.errors.InvalidArgument { message }`.
pub(crate) fn throw_invalid_argument(w: &mut OSWorker, message: &str) {
    let mark = w.root_mark();
    let msg_val = w.alloc_string_val(message);
    let r_msg = w.push_root(msg_val);
    if let Some(cls) = program_of(w).and_then(|p| p.find_reflect_class("errors", "InvalidArgument"))
    {
        let msg = w.get_root(r_msg);
        let inst = alloc_instance_with_fields(w, cls, &[], &[msg]);
        w.pop_roots_to(mark);
        w.raise_exception(inst);
    } else {
        w.pop_roots_to(mark);
        w.throw_error(bex2_abi::RtError::InvalidArgument(message));
    }
}

fn reflect_class_ty(w: &mut OSWorker, name: &str) -> ThinPtr<TypeObject> {
    if let Some(cls) = program_of(w).and_then(|p| p.find_reflect_class("", name)) {
        let head = unsafe { TypeHead::new(*cls.as_ref().type_tag(), cls.cast::<Object>()) };
        w.alloc_type(None, RealizedTy::Class(head, Box::new([])))
    } else {
        w.sentinels().unknown_type
    }
}

fn alloc_span_val(w: &mut OSWorker, sp: &crate::runtime_compile::CompileSpan) -> Value {
    let Some(span_cls) = program_of(w).and_then(|p| p.find_reflect_class("", "Span")) else {
        return Value::NULL;
    };
    let mark = w.root_mark();
    let file_v = match sp.file.as_deref() {
        Some(f) => w.alloc_string_val(f),
        None => Value::NULL,
    };
    let r_file = w.push_root(file_v);
    let start_v = Value::int(i64::try_from(sp.start).unwrap_or(i64::MAX));
    let end_v = Value::int(i64::try_from(sp.end).unwrap_or(i64::MAX));
    let inst = alloc_instance_with_fields(w, span_cls, &[], &[w.get_root(r_file), start_v, end_v]);
    w.pop_roots_to(mark);
    inst
}

fn alloc_highlights_array(
    w: &mut OSWorker,
    highlights: &[crate::runtime_compile::CompileDiagnosticHighlight],
) -> Value {
    let mark = w.root_mark();
    let hl_ty = reflect_class_ty(w, "DiagnosticHighlight");
    let arr = w.alloc_array_val(highlights.len(), hl_ty);
    let r_arr = w.push_root(arr);
    if let Some(hl_cls) =
        program_of(w).and_then(|p| p.find_reflect_class("", "DiagnosticHighlight"))
    {
        for h in highlights {
            let inner = w.root_mark();
            let start_v = Value::int(i64::from(h.start));
            let end_v = Value::int(i64::from(h.end));
            let kind_v = w.alloc_string_val(&h.kind);
            let r_kind = w.push_root(kind_v);
            let inst =
                alloc_instance_with_fields(w, hl_cls, &[], &[start_v, end_v, w.get_root(r_kind)]);
            let r_inst = w.push_root(inst);
            unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_inst)) };
            w.pop_roots_to(inner);
        }
    }
    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    res
}

fn alloc_annotations_array(
    w: &mut OSWorker,
    annotations: &[crate::runtime_compile::CompileDiagnosticAnnotation],
) -> Value {
    let mark = w.root_mark();
    let ann_ty = reflect_class_ty(w, "DiagnosticAnnotation");
    let arr = w.alloc_array_val(annotations.len(), ann_ty);
    let r_arr = w.push_root(arr);
    if let Some(ann_cls) =
        program_of(w).and_then(|p| p.find_reflect_class("", "DiagnosticAnnotation"))
    {
        for a in annotations {
            let inner = w.root_mark();
            let span_v = alloc_span_val(w, &a.span);
            let r_span = w.push_root(span_v);
            let msg_v = match a.message.as_deref() {
                Some(m) => w.alloc_string_val(m),
                None => Value::NULL,
            };
            let r_msg = w.push_root(msg_v);
            let hl_v = alloc_highlights_array(w, &a.message_highlights);
            let r_hl = w.push_root(hl_v);
            let primary_v = Value::boolean(a.is_primary);
            let inst = alloc_instance_with_fields(
                w,
                ann_cls,
                &[],
                &[
                    w.get_root(r_span),
                    w.get_root(r_msg),
                    w.get_root(r_hl),
                    primary_v,
                ],
            );
            let r_inst = w.push_root(inst);
            unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_inst)) };
            w.pop_roots_to(inner);
        }
    }
    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    res
}

fn alloc_related_info_array(
    w: &mut OSWorker,
    related: &[crate::runtime_compile::CompileDiagnosticRelatedInfo],
) -> Value {
    let mark = w.root_mark();
    let rel_ty = reflect_class_ty(w, "DiagnosticRelatedInfo");
    let arr = w.alloc_array_val(related.len(), rel_ty);
    let r_arr = w.push_root(arr);
    if let Some(rel_cls) =
        program_of(w).and_then(|p| p.find_reflect_class("", "DiagnosticRelatedInfo"))
    {
        for r in related {
            let inner = w.root_mark();
            let span_v = alloc_span_val(w, &r.span);
            let r_span = w.push_root(span_v);
            let msg_v = w.alloc_string_val(&r.message);
            let r_msg = w.push_root(msg_v);
            let hl_v = alloc_highlights_array(w, &r.message_highlights);
            let r_hl = w.push_root(hl_v);
            let fp_v = match r.file_path.as_deref() {
                Some(fp) => w.alloc_string_val(fp),
                None => Value::NULL,
            };
            let r_fp = w.push_root(fp_v);
            let inst = alloc_instance_with_fields(
                w,
                rel_cls,
                &[],
                &[
                    w.get_root(r_span),
                    w.get_root(r_msg),
                    w.get_root(r_hl),
                    w.get_root(r_fp),
                ],
            );
            let r_inst = w.push_root(inst);
            unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_inst)) };
            w.pop_roots_to(inner);
        }
    }
    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    res
}

/// Allocates a `reflect.Diagnostic[]` array from structured compiler diagnostics.
pub(crate) fn alloc_diagnostics_array(
    w: &mut OSWorker,
    diags: &[crate::runtime_compile::CompileDiagnostic],
) -> Value {
    let mark = w.root_mark();
    let diag_ty = reflect_class_ty(w, "Diagnostic");
    let arr = w.alloc_array_val(diags.len(), diag_ty);
    let r_arr = w.push_root(arr);
    if let Some(diag_cls) = program_of(w).and_then(|p| p.find_reflect_class("", "Diagnostic")) {
        for d in diags {
            let inner = w.root_mark();
            let code_v = w.alloc_string_val(&d.code);
            let r_code = w.push_root(code_v);
            let msg_v = w.alloc_string_val(&d.message);
            let r_dmsg = w.push_root(msg_v);
            let sev_v = w.alloc_string_val(d.severity.as_deref().unwrap_or("error"));
            let r_sev = w.push_root(sev_v);
            let headline_v = w.alloc_string_val(d.title.as_deref().unwrap_or(&d.message));
            let r_head = w.push_root(headline_v);
            let phase_v = match d.phase.as_deref() {
                Some(p @ ("parse" | "hir" | "validation" | "type")) => w.alloc_string_val(p),
                _ => Value::NULL,
            };
            let r_phase = w.push_root(phase_v);
            let primary_v = match d.primary_label.as_deref() {
                Some(p) => w.alloc_string_val(p),
                None => Value::NULL,
            };
            let r_primary = w.push_root(primary_v);
            let span_v = match &d.span {
                Some(sp) => alloc_span_val(w, sp),
                None => Value::NULL,
            };
            let r_span = w.push_root(span_v);
            let hl_v = alloc_highlights_array(w, &d.message_highlights);
            let r_hl = w.push_root(hl_v);
            let ann_v = alloc_annotations_array(w, &d.annotations);
            let r_ann = w.push_root(ann_v);
            let rel_v = alloc_related_info_array(w, &d.related_info);
            let r_rel = w.push_root(rel_v);
            let fields = [
                w.get_root(r_code),
                w.get_root(r_span),
                w.get_root(r_dmsg),
                w.get_root(r_sev),
                w.get_root(r_phase),
                w.get_root(r_head),
                w.get_root(r_primary),
                w.get_root(r_hl),
                w.get_root(r_ann),
                w.get_root(r_rel),
            ];
            let diag = alloc_instance_with_fields(w, diag_cls, &[], &fields);
            let r_diag = w.push_root(diag);
            unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_diag)) };
            w.pop_roots_to(inner);
        }
    }
    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    res
}

/// Throws `reflect.errors.CompilationError` with one diagnostic per entry of
/// `diags`; the error's message is the first diagnostic's.
pub(crate) fn throw_compilation_errors(
    w: &mut OSWorker,
    diags: &[crate::runtime_compile::CompileDiagnostic],
) {
    let Some(first) = diags.first() else {
        throw_compilation_error(w, "E_RUNTIME_INTERNAL", "compilation failed");
        return;
    };
    let message = if diags.len() == 1 {
        first.message.clone()
    } else {
        format!(
            "{} (and {} more diagnostics)",
            first.message,
            diags.len() - 1
        )
    };
    let mark = w.root_mark();
    let msg_val = w.alloc_string_val(&message);
    let r_msg = w.push_root(msg_val);
    let program = program_of(w);
    let (Some(err_cls), Some(_diag_cls)) = (
        program.and_then(|p| p.find_reflect_class("errors", "CompilationError")),
        program.and_then(|p| p.find_reflect_class("", "Diagnostic")),
    ) else {
        w.pop_roots_to(mark);
        throw_compilation_error(w, &first.code, &message);
        return;
    };
    let arr = alloc_diagnostics_array(w, diags);
    let r_arr = w.push_root(arr);
    let err = alloc_instance_with_fields(w, err_cls, &[], &[w.get_root(r_msg), w.get_root(r_arr)]);
    w.pop_roots_to(mark);
    w.raise_exception(err);
}

/// Throws `reflect.errors.CompilationError { message, diagnostics: [Diagnostic] }`.
pub(crate) fn throw_compilation_error(w: &mut OSWorker, code: &str, message: &str) {
    let mark = w.root_mark();
    let msg_val = w.alloc_string_val(message);
    let r_msg = w.push_root(msg_val);

    let err_cls = program_of(w).and_then(|p| p.find_reflect_class("errors", "CompilationError"));
    let Some(err_cls) = err_cls else {
        w.pop_roots_to(mark);
        w.throw_panic(bex2_abi::RtPanic::UserPanic(message));
        return;
    };

    let diag_cls = program_of(w).and_then(|p| p.find_reflect_class("", "Diagnostic"));
    let diags_arr = if let Some(diag_cls) = diag_cls {
        let diag_ty = {
            let cls_ref = unsafe { diag_cls.as_ref() };
            let head = unsafe { TypeHead::new(*cls_ref.type_tag(), diag_cls.cast::<Object>()) };
            w.alloc_type(None, RealizedTy::Class(head, Box::new([])))
        };
        let arr = w.alloc_array_val(1, diag_ty);
        let r_arr = w.push_root(arr);

        let code_v = w.alloc_string_val(code);
        let r_code = w.push_root(code_v);
        let sev_v = w.alloc_string_val("error");
        let r_sev = w.push_root(sev_v);
        let reflect_cls_ty = |w: &mut OSWorker, name: &str| {
            if let Some(cls) = program_of(w).and_then(|p| p.find_reflect_class("", name)) {
                let head = unsafe { TypeHead::new(*cls.as_ref().type_tag(), cls.cast::<Object>()) };
                w.alloc_type(None, RealizedTy::Class(head, Box::new([])))
            } else {
                w.sentinels().unknown_type
            }
        };
        let hl_ty = reflect_cls_ty(w, "DiagnosticHighlight");
        let hl_arr = w.alloc_array_val(0, hl_ty);
        let r_hl = w.push_root(hl_arr);
        let ann_ty = reflect_cls_ty(w, "DiagnosticAnnotation");
        let ann_arr = w.alloc_array_val(0, ann_ty);
        let r_ann = w.push_root(ann_arr);
        let rel_ty = reflect_cls_ty(w, "DiagnosticRelatedInfo");
        let rel_arr = w.alloc_array_val(0, rel_ty);
        let r_rel = w.push_root(rel_arr);

        let diag_fields = [
            w.get_root(r_code), // code
            Value::NULL,        // span
            w.get_root(r_msg),  // message
            w.get_root(r_sev),  // severity
            Value::NULL,        // phase
            w.get_root(r_msg),  // headline
            Value::NULL,        // primary_label
            w.get_root(r_hl),   // message_highlights
            w.get_root(r_ann),  // annotations
            w.get_root(r_rel),  // related_info
        ];
        let diag = alloc_instance_with_fields(w, diag_cls, &[], &diag_fields);
        let r_diag = w.push_root(diag);
        unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_diag)) };
        w.get_root(r_arr)
    } else {
        let unknown_ty = w.sentinels().unknown_type;
        w.alloc_array_val(0, unknown_ty)
    };
    let r_diags = w.push_root(diags_arr);
    let err =
        alloc_instance_with_fields(w, err_cls, &[], &[w.get_root(r_msg), w.get_root(r_diags)]);
    w.pop_roots_to(mark);
    w.raise_exception(err);
}

/// Enforces the private `_ty` kind invariant on a reflection kind view, throwing
/// a user panic if user code forged or overwrote `_ty`.
pub(crate) fn view_type_val(
    w: &mut OSWorker,
    view: Value,
    expected: TypeKind,
) -> Option<(Value, RealizedTy<TypeHead>)> {
    if unsafe { value_layout(view) } != Some(ObjectLayout::Instance) {
        throw_user_panic(
            w,
            &format!(
                "reflect.{} receiver is not an instance",
                kind_class_name(expected)
            ),
        );
        return None;
    }
    let raw = value_as_raw_ptr(view);
    let inst_ptr =
        unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let inst_ref = unsafe { inst_ptr.as_ref() };
    let ta_count = usize::from(*inst_ref.type_args());
    let slots = unsafe { instance_slots_ptr(raw) };
    let ty_val = unsafe { (*slots.add(ta_count)).get_relaxed() };

    let Some(ty) = read_type_ty(ty_val) else {
        throw_user_panic(
            w,
            &format!(
                "reflect.{} `_ty` holds a non-`reflect.Type` type; the field is private to \
                 reflection and must keep its view's kind",
                kind_class_name(expected)
            ),
        );
        return None;
    };
    let actual = classify_native_type(&ty);
    if actual != expected {
        throw_user_panic(
            w,
            &format!(
                "reflect.{} `_ty` holds a {}-kind type; the field is private to \
                 reflection and must keep its view's kind",
                kind_class_name(expected),
                actual.name(),
            ),
        );
        return None;
    }
    Some((ty_val, ty))
}

/// Reconstructs the concrete BAML [`RealizedTy<TypeHead>`] of a callable object
/// (`RawFunction`, `RealizedFunction`, `Closure`, `BoundMethod`, `HostClosure`).
pub(crate) fn callable_realized_ty(w: &OSWorker, val: Value) -> Option<RealizedTy<TypeHead>> {
    let layout = unsafe { value_layout(val) }?;
    let raw = value_as_raw_ptr(val);
    let ctx = RuntimeTypeContext::from_worker(w);

    match layout {
        ObjectLayout::RawFunction => {
            let func = unsafe { &*raw.cast::<RawFunctionObject>() };
            reconstruct_raw_fn_ty(func, &[], false, ctx)
        }
        ObjectLayout::RealizedFunction => {
            let rf = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let rf_ref = unsafe { rf.as_ref() };
            let func = unsafe { rf_ref.function().as_ref() };
            let bound: Vec<RealizedTy<TypeHead>> = rf_ref
                .type_args()
                .iter()
                .map(|t| unsafe { t.as_ref().ty.clone() })
                .collect();
            reconstruct_raw_fn_ty(&func, &bound, false, ctx)
        }
        ObjectLayout::Closure => {
            let cl =
                unsafe { ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cl_ref = unsafe { cl.as_ref() };
            let func = unsafe { cl_ref.function().as_ref() };
            let n_ta = usize::try_from(func.type_args.len()).unwrap_or(usize::MAX);
            let bound: Vec<RealizedTy<TypeHead>> = cl_ref
                .captures()
                .iter()
                .take(n_ta)
                .map(|c| unsafe { c.generic.as_ref().ty.clone() })
                .collect();
            reconstruct_raw_fn_ty(&func, &bound, false, ctx)
        }
        ObjectLayout::BoundMethod => {
            let bm = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let bm_ref = unsafe { bm.as_ref() };
            let func = unsafe { bm_ref.function().as_ref() };
            let bound: Vec<RealizedTy<TypeHead>> = bm_ref
                .type_args()
                .iter()
                .map(|t| unsafe { t.as_ref().ty.clone() })
                .collect();
            reconstruct_raw_fn_ty(&func, &bound, true, ctx)
        }
        ObjectLayout::HostClosure => {
            let hc = unsafe {
                ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let hc_ref = unsafe { hc.as_ref() };
            let params: Box<[RealizedFunctionParamTy<TypeHead>]> = hc_ref
                .params()
                .iter()
                .map(|p| RealizedFunctionParamTy {
                    name: None,
                    ty: unsafe { p.as_ref().ty.clone() },
                    mode: FunctionParamMode::Required,
                })
                .collect();
            let ret = unsafe { hc_ref.return_ty().as_ref().ty.clone() };
            let throws = unsafe { hc_ref.throws_ty().as_ref().ty.clone() };
            Some(RealizedTy::Function {
                params,
                ret: Box::new(ret),
                throws: Box::new(throws),
            })
        }
        _ => None,
    }
}

fn reconstruct_raw_fn_ty(
    func: &RawFunctionObject,
    bound_type_args: &[RealizedTy<TypeHead>],
    drop_self: bool,
    ctx: RuntimeTypeContext<'_>,
) -> Option<RealizedTy<TypeHead>> {
    let sig_ptr = func.signature?;
    let sig = unsafe { sig_ptr.as_ref() };
    let all_params = unsafe { func.value_args.as_slice_unchecked() };
    let skip = usize::from(drop_self && !all_params.is_empty());
    let mut params = Vec::with_capacity(all_params.len().saturating_sub(skip));
    for p in all_params.iter().skip(skip) {
        let ty = p.ty.substitute(bound_type_args, &ctx).ok()?;
        let name_str: &str = &p.name;
        params.push(RealizedFunctionParamTy {
            name: (!name_str.is_empty()).then(|| Name::new(name_str)),
            ty,
            mode: if p.is_kwarg {
                FunctionParamMode::Optional
            } else {
                FunctionParamMode::Required
            },
        });
    }
    let ret = sig.ret_ty.substitute(bound_type_args, &ctx).ok()?;
    let throws = sig.throws_ty.substitute(bound_type_args, &ctx).ok()?;
    Some(RealizedTy::Function {
        params: params.into_boxed_slice(),
        ret: Box::new(ret),
        throws: Box::new(throws),
    })
}

/// Computes the concrete value type of `val` (never a literal type) for
/// `reflect.Type.of_value(val)` (BEP-066 K-12 / K-13).
pub(crate) fn value_concrete_ty(w: &OSWorker, val: Value) -> Option<RealizedTy<TypeHead>> {
    if val.is_null() {
        return Some(RealizedTy::Null);
    }
    if val.as_boolean().is_some() {
        return Some(RealizedTy::Bool);
    }
    if val.as_int().is_some() {
        return Some(RealizedTy::Int);
    }
    if val.as_float().is_some() {
        return Some(RealizedTy::Float);
    }
    if val.is_omitted() {
        return None;
    }
    let layout = unsafe { value_layout(val) }?;
    let raw = value_as_raw_ptr(val);
    match layout {
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
            Some(RealizedTy::String)
        }
        ObjectLayout::Bytes => Some(RealizedTy::Uint8Array),
        ObjectLayout::BigInt => Some(RealizedTy::Bigint),
        ObjectLayout::Type => Some(RealizedTy::Type),
        ObjectLayout::EnumVariant => {
            let ev = raw.cast::<EnumVariantObject>();
            let owner = unsafe { (*ev).owner };
            let owner_ref = unsafe { owner.as_ref() };
            let head = unsafe { TypeHead::new(*owner_ref.type_tag(), owner.cast::<Object>()) };
            Some(RealizedTy::Enum(head))
        }
        ObjectLayout::Instance => {
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let inst_ref = unsafe { inst.as_ref() };
            let cls = *inst_ref.class();
            let cls_ref = unsafe { cls.as_ref() };
            let head = unsafe { TypeHead::new(*cls_ref.type_tag(), cls.cast::<Object>()) };
            let ta_count = usize::from(*inst_ref.type_args());
            let slots = unsafe { instance_slots_ptr(raw) };
            let mut args = Vec::with_capacity(ta_count);
            for i in 0..ta_count {
                let tv = unsafe { (*slots.add(i)).get_relaxed() };
                args.push(read_type_ty(tv).unwrap_or(RealizedTy::Unknown));
            }
            Some(RealizedTy::Class(head, args.into_boxed_slice()))
        }
        ObjectLayout::RustInstance => {
            let ri = unsafe {
                ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let ri_ref = unsafe { ri.as_ref() };
            let cls = *ri_ref.class();
            let cls_ref = unsafe { cls.as_ref() };
            let head = unsafe { TypeHead::new(*cls_ref.type_tag(), cls.cast::<Object>()) };
            let args: Box<[RealizedTy<TypeHead>]> = ri_ref
                .slots()
                .iter()
                .map(|s| unsafe { s.as_ref().ty.clone() })
                .collect();
            Some(RealizedTy::Class(head, args))
        }
        ObjectLayout::Array => {
            let arr = raw.cast::<ArrayObject>();
            let elem = unsafe { (*arr).ty.as_ref().ty.clone() };
            Some(RealizedTy::List(Box::new(elem)))
        }
        ObjectLayout::Map => {
            let map = raw.cast::<MapObject>();
            let key = unsafe { (*map).key_ty.as_ref().ty.clone() };
            let value = unsafe { (*map).value_ty.as_ref().ty.clone() };
            Some(RealizedTy::Map {
                key: Box::new(key),
                value: Box::new(value),
            })
        }
        ObjectLayout::Tuple => {
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            let slots = unsafe { tuple_data_ptr(raw) };
            let mut elems = Vec::with_capacity(len);
            for i in 0..len {
                let slot = unsafe { &*slots.add(i) };
                let ty = unsafe { slot.ty.as_ref().ty.clone() };
                elems.push(ty);
            }
            Some(RealizedTy::Tuple(elems.into_boxed_slice()))
        }
        ObjectLayout::RawFunction
        | ObjectLayout::RealizedFunction
        | ObjectLayout::Closure
        | ObjectLayout::BoundMethod
        | ObjectLayout::HostClosure => {
            Some(callable_realized_ty(w, val).unwrap_or(RealizedTy::Unknown))
        }
        ObjectLayout::Future => {
            let fut = raw.cast::<bex2_heap_types::FutureObject>();
            let ty = unsafe { (*fut).ty }.map_or_else(
                || RealizedTy::Future(Box::new(RealizedTy::Unknown), Box::new(RealizedTy::Never)),
                |ptr| unsafe { ptr.as_ref().ty.clone() },
            );
            Some(ty)
        }
        _ => None,
    }
}

/// Computes the most-specific singleton type of `val` (preserving literal values
/// and enum variants) for membership tests via `TypeContext::is_subtype`.
pub(crate) fn value_singleton_ty(w: &OSWorker, val: Value) -> Option<RealizedTy<TypeHead>> {
    if let Some(b) = val.as_boolean() {
        return Some(RealizedTy::Literal(Literal::Bool(b), Freshness::Regular));
    }
    if let Some(n) = val.as_int() {
        return Some(RealizedTy::Literal(Literal::Int(n), Freshness::Regular));
    }
    if let Some(f) = val.as_float()
        && !f.is_nan()
    {
        let canonical = if f == 0.0 { 0.0 } else { f };
        return Some(RealizedTy::Literal(
            Literal::Float(canonical.to_string()),
            Freshness::Regular,
        ));
    }
    if let Some(layout) = unsafe { value_layout(val) } {
        match layout {
            ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
                let s = unsafe { read_str(val) }?;
                return Some(RealizedTy::Literal(
                    Literal::String(s.to_owned()),
                    Freshness::Regular,
                ));
            }
            ObjectLayout::BigInt => {
                let bi = unsafe { bigint_to_num(val) };
                return Some(RealizedTy::Literal(Literal::Bigint(bi), Freshness::Regular));
            }
            ObjectLayout::EnumVariant => {
                let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
                let owner = unsafe { (*ev).owner };
                let owner_ref = unsafe { owner.as_ref() };
                let head = unsafe { TypeHead::new(*owner_ref.type_tag(), owner.cast::<Object>()) };
                let vname = unsafe { &*(*ev).name };
                return Some(RealizedTy::EnumVariant(head, Name::new(vname)));
            }
            _ => {}
        }
    }
    value_concrete_ty(w, val)
}

/// Exact canonical membership test using `baml_type::normalize::TypeContext::is_subtype`
/// (zero re-implemented subtyping!).
pub(crate) fn value_fits_ty(w: &OSWorker, val: Value, expected: &RealizedTy<TypeHead>) -> bool {
    if matches!(expected, RealizedTy::Unknown) {
        return true;
    }
    if let Some(text) = unsafe { read_str(val) } {
        // Decided on the borrowed text: the singleton type would own a copy.
        match expected {
            RealizedTy::String => return true,
            RealizedTy::Literal(Literal::String(lit), _) => return lit.as_str() == text,
            RealizedTy::Union(members) => return members.iter().any(|m| value_fits_ty(w, val, m)),
            RealizedTy::Interface(..) | RealizedTy::TypeAlias(_) => {}
            _ => return false,
        }
    }
    let Some(val_ty) = value_singleton_ty(w, val) else {
        return false;
    };
    let ctx = RuntimeTypeContext::from_worker(w);
    ctx.is_subtype(&Ty::from(&val_ty), &Ty::from(expected))
}

/// A `reflect.Union` view of the union of `members`, flat and without repeats.
/// One distinct member still makes a (one-member) union, so the view's kind holds.
pub(crate) fn alloc_union_view(w: &mut OSWorker, members: Vec<RealizedTy<TypeHead>>) -> Value {
    let ty = match RealizedTy::Union(members.into()).flatten_union() {
        union @ RealizedTy::Union(_) => union,
        single => RealizedTy::Union(Box::new([single])),
    };
    // Type objects are interned and never move, so this needs no root.
    let ty_val = alloc_type_val(w, ty);
    alloc_kind_view(w, TypeKind::Union, ty_val)
}

/// Reads all `(String, Value)` entries from a BAML `map<string, V>` in insertion order
/// via a consistent seqlock snapshot.
///
/// # GC Safety
/// The returned `Value`s are **unrooted** — callers must root them before any GC
/// allocation or safepoint.
pub(crate) fn read_string_map_entries(
    w: &mut OSWorker,
    map_val: Value,
) -> Option<Vec<(String, Value)>> {
    if unsafe { value_layout(map_val) } != Some(ObjectLayout::Map) {
        return None;
    }
    let mark = w.root_mark();
    let r_map = w.push_root(map_val);
    let entries = unsafe { snapshot_map_entries_rooted(w, r_map) };
    w.pop_roots_to(mark);
    let mut out = Vec::with_capacity(entries.len());
    for (k, v, _) in entries {
        let ks = unsafe { read_str(k) }?.to_owned();
        out.push((ks, v));
    }
    Some(out)
}

/// Reads all `Value` elements from a BAML array snapshot.
pub(crate) fn read_array_elements(arr_val: Value) -> Option<Vec<Value>> {
    if unsafe { value_layout(arr_val) } != Some(ObjectLayout::Array) {
        return None;
    }
    let arr = value_as_raw_ptr(arr_val).cast::<ArrayObject>();
    let (len, st) = unsafe { snapshot_array_len_and_storage(arr) };
    let mut out = Vec::with_capacity(len);
    if len == 0 {
        return Some(out);
    }
    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
    for i in 0..len {
        out.push(unsafe { (*data.add(i)).get_relaxed() });
    }
    Some(out)
}

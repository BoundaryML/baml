use std::ptr::NonNull;

use baml_type::{
    CallLayout, ClosureKind, FunctionParamMode, Name, ParamOwnership, RealizedFunctionParamTy,
    RealizedTy, Ty, normalize::TypeContext,
};
use bex2_abi::{
    OSWorker, PreparedCallArgs, TAG_OBJ_FUNCTION, array_storage_data_ptr, value_as_raw_ptr,
    value_from_parts, value_layout, write_out,
};
use bex2_heap_types::{
    ArrayObject, BoundMethodObject, CalleeLayout, ClosureObject, FunctionIdentity,
    HostClosureObject, Object, ObjectLayout, RawFunctionObject, RealizedFunctionObject, ThinPtr,
    TypeHead, TypeObject, Value, closure_kind_from_u8, param_ownership_from_u8,
};

#[inline]
pub(super) const fn bound_tas_from_layout(layout: CalleeLayout) -> Option<usize> {
    layout.bound_tas()
}
pub(crate) unsafe fn alloc_realized_fn_val(
    w: &mut OSWorker,
    entry: bex2_heap_types::EntryPoint,
    raw_fn: ThinPtr<RawFunctionObject>,
    ta_ptrs: &[ThinPtr<TypeObject>],
    bound_len: usize,
) -> Value {
    let rf = unsafe {
        w.alloc_realized_function_with_entry(
            CalleeLayout::from_bound_tas(bound_len),
            entry,
            raw_fn,
            ta_ptrs,
        )
    };
    unsafe { Value::object(TAG_OBJ_FUNCTION, rf.cast::<Object>()) }
}

pub(crate) unsafe fn alloc_bound_method_val(
    w: &mut OSWorker,
    entry: bex2_heap_types::EntryPoint,
    raw_fn: ThinPtr<RawFunctionObject>,
    recv: Value,
    ta_ptrs: &[ThinPtr<TypeObject>],
    bound_len: usize,
) -> Value {
    let bm = unsafe {
        w.alloc_bound_method_with_entry(
            CalleeLayout::from_bound_tas(bound_len),
            entry,
            raw_fn,
            recv,
            ta_ptrs,
        )
    };
    unsafe { Value::object(TAG_OBJ_FUNCTION, bm.cast::<Object>()) }
}

fn fn_call_layout(func: &RawFunctionObject, skip: usize) -> CallLayout {
    let params = unsafe { func.value_args.as_slice_unchecked() };
    let start = skip.min(params.len());
    CallLayout(
        params[start..]
            .iter()
            .map(|p| p.is_kwarg.then(|| Name::new(&*p.name)))
            .collect(),
    )
}

/// Fills the worker's `call_args` with `args` followed by `type_args` (as `Value`s).
///
/// The returned pointers are valid until this worker prepares its next indirect call or
/// collects, so the caller must hand them to a trampoline before either can happen.
fn write_call_args(
    w: &mut OSWorker,
    args: &[Value],
    type_args: &[ThinPtr<TypeObject>],
) -> PreparedCallArgs {
    let buf = &mut w.ext.call_args;
    buf.clear();
    buf.extend_from_slice(args);
    buf.extend(
        type_args
            .iter()
            .map(|t| unsafe { Value::object(bex2_abi::TAG_OBJ_TYPE, t.cast::<Object>()) }),
    );
    let (args, type_args) = buf.split_at(args.len());
    PreparedCallArgs {
        args: bex2_heap_types::AbiPtr::new(args.as_ptr()),
        arg_count: args.len() as u64,
        type_args: bex2_heap_types::AbiPtr::new(type_args.as_ptr()),
        type_arg_count: type_args.len() as u64,
    }
}

fn write_call_args_vals(w: &mut OSWorker, args: &[Value], type_args: &[Value]) -> PreparedCallArgs {
    let buf = &mut w.ext.call_args;
    buf.clear();
    buf.extend_from_slice(args);
    buf.extend_from_slice(type_args);
    let (args, type_args) = buf.split_at(args.len());
    PreparedCallArgs {
        args: bex2_heap_types::AbiPtr::new(args.as_ptr()),
        arg_count: args.len() as u64,
        type_args: bex2_heap_types::AbiPtr::new(type_args.as_ptr()),
        type_arg_count: type_args.len() as u64,
    }
}

use super::{
    alloc_instance_with_fields, alloc_type_val, arg_at, program_of, read_string_map_entries,
    read_type_ty, throw_compilation_error, throw_user_panic, type_context::RuntimeTypeContext,
    value_concrete_ty, value_fits_ty,
};
use crate::ops::{array_push, map_remove, map_set, snapshot_array_len_and_storage};

struct ReconstructedCallable {
    name: Option<String>,
    docstring: Option<String>,
    closure_kind: ClosureKind,
    has_lends: bool,
    params: Box<[RealizedFunctionParamTy<TypeHead>]>,
    ret: RealizedTy<TypeHead>,
    throws: RealizedTy<TypeHead>,
    entry: *const u8,
    prefix_arg: Option<Value>,
    bound_type_args: Vec<ThinPtr<TypeObject>>,
}

fn declared_fn_name(func: &RawFunctionObject) -> Option<String> {
    match &func.identity {
        FunctionIdentity::Free(local) => Some((*local.name).to_owned()),
        FunctionIdentity::ClassMethod { name, .. }
        | FunctionIdentity::InterfaceDefaultMethod { name, .. }
        | FunctionIdentity::InterfaceDefaultImplMethod { name, .. }
        | FunctionIdentity::ImplMethod { name, .. } => Some((**name).to_owned()),
        FunctionIdentity::Lambda { .. }
        | FunctionIdentity::TaggedTemplateBody { .. }
        | FunctionIdentity::Init
        | FunctionIdentity::InitLet(_)
        | FunctionIdentity::InitText => None,
    }
}

enum CallableExtractError {
    NotCallable,
    UnspecializedGeneric(String),
}

fn extract_callable(
    w: &OSWorker,
    f_val: Value,
) -> Result<ReconstructedCallable, CallableExtractError> {
    let Some(layout) = (unsafe { value_layout(f_val) }) else {
        return Err(CallableExtractError::NotCallable);
    };
    let raw = value_as_raw_ptr(f_val);
    let ctx = RuntimeTypeContext::from_worker(w);

    match layout {
        ObjectLayout::RawFunction => {
            let fn_ptr = unsafe {
                ThinPtr::<RawFunctionObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let func = unsafe { fn_ptr.as_ref() };
            let name = declared_fn_name(&func);
            if func.body_required_type_args > 0 {
                return Err(CallableExtractError::UnspecializedGeneric(
                    name.unwrap_or_else(|| "<anonymous>".to_owned()),
                ));
            }
            let (params, ret, throws) =
                reconstruct_raw_sig(&func, &[], false, ctx).ok_or_else(|| {
                    if !func.type_args.is_empty() {
                        CallableExtractError::UnspecializedGeneric(
                            name.clone().unwrap_or_else(|| "<anonymous>".to_owned()),
                        )
                    } else {
                        CallableExtractError::NotCallable
                    }
                })?;
            Ok(ReconstructedCallable {
                name,
                docstring: func.docstring.as_deref().map(str::to_owned),
                closure_kind: closure_kind_from_u8(func.closure_kind),
                has_lends: func.has_lends,
                params,
                ret,
                throws,
                entry: func.entry.as_ptr().as_ptr().cast_const(),
                prefix_arg: None,
                bound_type_args: Vec::new(),
            })
        }
        ObjectLayout::RealizedFunction => {
            let rf = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let rf_ref = unsafe { rf.as_ref() };
            let func = unsafe { rf_ref.function().as_ref() };
            let name = declared_fn_name(&func);
            let ta_ptrs: Vec<ThinPtr<TypeObject>> = rf_ref.type_args().to_vec();
            let bound_count = rf_ref
                .layout()
                .bound_tas()
                .unwrap_or(ta_ptrs.len())
                .min(ta_ptrs.len());
            if usize::from(func.body_required_type_args) > bound_count {
                return Err(CallableExtractError::UnspecializedGeneric(
                    name.unwrap_or_else(|| "<anonymous>".to_owned()),
                ));
            }
            let bound: Vec<RealizedTy<TypeHead>> = ta_ptrs
                .iter()
                .take(bound_count)
                .map(|t| unsafe { t.as_ref().ty.clone() })
                .collect();
            let (params, ret, throws) =
                reconstruct_raw_sig(&func, &bound, false, ctx).ok_or_else(|| {
                    CallableExtractError::UnspecializedGeneric(
                        name.clone().unwrap_or_else(|| "<anonymous>".to_owned()),
                    )
                })?;
            Ok(ReconstructedCallable {
                name,
                docstring: func.docstring.as_deref().map(str::to_owned),
                closure_kind: closure_kind_from_u8(func.closure_kind),
                has_lends: func.has_lends,
                params,
                ret,
                throws,
                entry: rf_ref.entry().as_ptr().as_ptr().cast_const(),
                prefix_arg: None,
                bound_type_args: ta_ptrs,
            })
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
            let (params, ret, throws) = reconstruct_raw_sig(&func, &bound, false, ctx)
                .ok_or(CallableExtractError::NotCallable)?;
            Ok(ReconstructedCallable {
                name: None,
                docstring: func.docstring.as_deref().map(str::to_owned),
                closure_kind: closure_kind_from_u8(func.closure_kind),
                has_lends: func.has_lends,
                params,
                ret,
                throws,
                entry: cl_ref.entry().as_ptr().as_ptr().cast_const(),
                prefix_arg: Some(f_val),
                bound_type_args: Vec::new(),
            })
        }
        ObjectLayout::BoundMethod => {
            let bm = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let bm_ref = unsafe { bm.as_ref() };
            let func = unsafe { bm_ref.function().as_ref() };
            let name = declared_fn_name(&func);
            let ta_ptrs: Vec<ThinPtr<TypeObject>> = bm_ref.type_args().to_vec();
            let bound_count = bm_ref
                .layout()
                .bound_tas()
                .unwrap_or(ta_ptrs.len())
                .min(ta_ptrs.len());
            if usize::from(func.body_required_type_args) > bound_count {
                return Err(CallableExtractError::UnspecializedGeneric(
                    name.unwrap_or_else(|| "<anonymous>".to_owned()),
                ));
            }
            let bound: Vec<RealizedTy<TypeHead>> = ta_ptrs
                .iter()
                .take(bound_count)
                .map(|t| unsafe { t.as_ref().ty.clone() })
                .collect();
            let (params, ret, throws) =
                reconstruct_raw_sig(&func, &bound, true, ctx).ok_or_else(|| {
                    CallableExtractError::UnspecializedGeneric(
                        name.clone().unwrap_or_else(|| "<anonymous>".to_owned()),
                    )
                })?;
            let recv = *bm_ref.receiver();
            Ok(ReconstructedCallable {
                name,
                docstring: func.docstring.as_deref().map(str::to_owned),
                closure_kind: closure_kind_from_u8(func.closure_kind),
                has_lends: func.has_lends,
                params,
                ret,
                throws,
                entry: bm_ref.entry().as_ptr().as_ptr().cast_const(),
                prefix_arg: Some(recv),
                bound_type_args: ta_ptrs,
            })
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
                    ownership: baml_type::ParamOwnership::Look,
                })
                .collect();
            let ret = unsafe { hc_ref.return_ty().as_ref().ty.clone() };
            let throws = unsafe { hc_ref.throws_ty().as_ref().ty.clone() };
            Ok(ReconstructedCallable {
                name: None,
                docstring: None,
                closure_kind: ClosureKind::Shared,
                has_lends: false,
                params,
                ret,
                throws,
                entry: hc_ref.entry().as_ptr().as_ptr().cast_const(),
                prefix_arg: Some(f_val),
                bound_type_args: Vec::new(),
            })
        }
        _ => Err(CallableExtractError::NotCallable),
    }
}

#[allow(clippy::type_complexity)]
fn reconstruct_raw_sig(
    func: &RawFunctionObject,
    bound_type_args: &[RealizedTy<TypeHead>],
    drop_self: bool,
    ctx: RuntimeTypeContext<'_>,
) -> Option<(
    Box<[RealizedFunctionParamTy<TypeHead>]>,
    RealizedTy<TypeHead>,
    RealizedTy<TypeHead>,
)> {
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
            ownership: param_ownership_from_u8(p.ownership),
        });
    }
    let ret = sig.ret_ty.substitute(bound_type_args, &ctx).ok()?;
    let throws = sig.throws_ty.substitute(bound_type_args, &ctx).ok()?;
    Some((params.into_boxed_slice(), ret, throws))
}

fn throw_invalid_argument_error(
    w: &mut OSWorker,
    argument: &str,
    expected: RealizedTy<TypeHead>,
    got: RealizedTy<TypeHead>,
) {
    let mark = w.root_mark();
    let arg_v = w.alloc_string_val(argument);
    let r_arg = w.push_root(arg_v);
    let exp_v = alloc_type_val(w, expected);
    let r_exp = w.push_root(exp_v);
    let got_v = alloc_type_val(w, got);
    let r_got = w.push_root(got_v);

    if let Some(err_cls) =
        program_of(w).and_then(|p| p.find_reflect_class("", "InvalidArgumentError"))
    {
        let fields = [w.get_root(r_arg), w.get_root(r_exp), w.get_root(r_got)];
        let inst = alloc_instance_with_fields(w, err_cls, &[], &fields);
        w.pop_roots_to(mark);
        w.raise_exception(inst);
    } else {
        w.pop_roots_to(mark);
        throw_user_panic(w, &format!("call_dynamic: invalid argument `{argument}`"));
    }
}

fn is_float_slot(ty: &RealizedTy<TypeHead>) -> bool {
    match ty {
        RealizedTy::Float => true,
        RealizedTy::Union(members) => {
            members.iter().any(is_float_slot)
                && members
                    .iter()
                    .all(|m| matches!(m, RealizedTy::Null) || is_float_slot(m))
        }
        _ => false,
    }
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn prepare_call_any_argument(
    w: &OSWorker,
    value: Value,
    expected: &RealizedTy<TypeHead>,
) -> Option<Value> {
    if let Some(number) = value.as_int()
        && is_float_slot(expected)
    {
        let widened = number as f64;
        if widened as i128 != i128::from(number) {
            return None;
        }
        return Some(Value::float(widened));
    }
    value_fits_ty(w, value, expected).then_some(value)
}

#[unsafe(export_name = "__baml_rust_F_7_reflect_0_9_signature")]
pub unsafe extern "C" fn reflect_signature(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
    let w = unsafe { &mut *worker };
    let f_val = unsafe { arg_at(argv, 0) };
    let Ok(info) = extract_callable(w, f_val) else {
        throw_user_panic(w, "reflect.signature expects a concrete function value");
        return;
    };

    let arg_cls = program_of(w)
        .and_then(|p| p.find_reflect_class("", "Arg"))
        .expect("reflect.Arg class missing from static metadata");
    let sig_cls = program_of(w)
        .and_then(|p| p.find_reflect_class("", "Signature"))
        .expect("reflect.Signature class missing from static metadata");

    let mark = w.root_mark();
    let r_func = w.push_root(super::kinds::signature_tag_source(f_val));
    let arg_ty_val = {
        let acls_ref = unsafe { arg_cls.as_ref() };
        let head = unsafe { TypeHead::new(*acls_ref.type_tag(), arg_cls.cast::<Object>()) };
        alloc_type_val(w, RealizedTy::Class(head, Box::new([])))
    };
    let r_arg_ty = w.push_root(arg_ty_val);
    let arg_ty =
        super::type_val_to_ptr(w.get_root(r_arg_ty)).unwrap_or_else(|| w.sentinels().unknown_type);
    let args_arr = w.alloc_array_val(info.params.len(), arg_ty);
    let r_args = w.push_root(args_arr);
    let str_ty = w.sentinels().string_type;
    let arg_ty =
        super::type_val_to_ptr(w.get_root(r_arg_ty)).unwrap_or_else(|| w.sentinels().unknown_type);
    let opts_map = w.alloc_map_val(info.params.len(), str_ty, arg_ty);
    let r_opts = w.push_root(opts_map);

    let mut pos_idx = 0usize;
    for param in &info.params {
        match param.mode {
            FunctionParamMode::Required => {
                let iter_mark = w.root_mark();
                let pname = param
                    .name
                    .as_ref()
                    .map_or_else(|| format!("$arg{pos_idx}"), |n| n.as_str().to_owned());
                pos_idx += 1;
                let nv = w.alloc_string_val(&pname);
                let r_nv = w.push_root(nv);
                let tv = alloc_type_val(w, param.ty.clone());
                let r_tv = w.push_root(tv);
                let arg_inst = alloc_instance_with_fields(
                    w,
                    arg_cls,
                    &[],
                    &[w.get_root(r_nv), w.get_root(r_tv)],
                );
                let r_inst = w.push_root(arg_inst);
                unsafe { array_push(w, w.get_root(r_args), w.get_root(r_inst)) };
                w.pop_roots_to(iter_mark);
            }
            FunctionParamMode::Optional => {
                if let Some(name) = &param.name {
                    let iter_mark = w.root_mark();
                    let nv = w.alloc_string_val(name.as_str());
                    let r_nv = w.push_root(nv);
                    let tv = alloc_type_val(w, param.ty.clone());
                    let r_tv = w.push_root(tv);
                    let arg_inst = alloc_instance_with_fields(
                        w,
                        arg_cls,
                        &[],
                        &[w.get_root(r_nv), w.get_root(r_tv)],
                    );
                    let r_inst = w.push_root(arg_inst);
                    unsafe { map_set(w, w.get_root(r_opts), w.get_root(r_nv), w.get_root(r_inst)) };
                    w.pop_roots_to(iter_mark);
                }
            }
        }
    }

    let name_val = info
        .name
        .as_deref()
        .map_or(Value::NULL, |s| w.alloc_string_val(s));
    let r_name = w.push_root(name_val);
    let ret_val = alloc_type_val(w, info.ret);
    let r_ret = w.push_root(ret_val);
    let err_val = alloc_type_val(w, info.throws);
    let r_err = w.push_root(err_val);
    let doc_val = info
        .docstring
        .as_deref()
        .map_or(Value::NULL, |s| w.alloc_string_val(s));
    let r_doc = w.push_root(doc_val);

    let sig_fields = [
        w.get_root(r_name),
        w.get_root(r_args),
        w.get_root(r_opts),
        w.get_root(r_ret),
        w.get_root(r_err),
        w.get_root(r_doc),
        w.get_root(r_func),
    ];
    let sig_inst = alloc_instance_with_fields(w, sig_cls, &[], &sig_fields);
    w.pop_roots_to(mark);

    unsafe { write_out(out, sig_inst) };
}

fn extract_callable_or_throw(
    w: &mut OSWorker,
    f_val: Value,
    generic_context: &str,
    not_callable_msg: &str,
) -> Option<ReconstructedCallable> {
    match extract_callable(w, f_val) {
        Ok(info) => Some(info),
        Err(CallableExtractError::UnspecializedGeneric(name)) => {
            throw_compilation_error(
                w,
                "E0165",
                &format!(
                    "generic function `{name}` cannot be invoked {generic_context}: its body needs type arguments"
                ),
            );
            None
        }
        Err(CallableExtractError::NotCallable) => {
            throw_user_panic(w, not_callable_msg);
            None
        }
    }
}

struct RootedCallableMeta {
    r_prefix: Option<usize>,
    r_bound_tas: Vec<usize>,
}

fn root_callable_meta(w: &mut OSWorker, info: &ReconstructedCallable) -> RootedCallableMeta {
    let r_prefix = info.prefix_arg.map(|v| w.push_root(v));
    let r_bound_tas = info
        .bound_type_args
        .iter()
        .map(|&tptr| {
            let tv = unsafe { Value::object(bex2_abi::TAG_OBJ_TYPE, tptr.cast::<Object>()) };
            w.push_root(tv)
        })
        .collect();
    RootedCallableMeta {
        r_prefix,
        r_bound_tas,
    }
}

fn reload_callable_meta(
    w: &OSWorker,
    info: &mut ReconstructedCallable,
    rooted: &RootedCallableMeta,
) {
    if let Some(rp) = rooted.r_prefix {
        info.prefix_arg = Some(w.get_root(rp));
    }
    for (slot, &rt) in info.bound_type_args.iter_mut().zip(&rooted.r_bound_tas) {
        let raw = bex2_abi::value_as_raw_ptr(w.get_root(rt));
        *slot = unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    }
}

fn value_matches_mut_param(w: &OSWorker, val: Value, expected: &RealizedTy<TypeHead>) -> bool {
    if matches!(expected, RealizedTy::Unknown) {
        true
    } else {
        let ctx = RuntimeTypeContext::from_worker(w);
        value_concrete_ty(w, val)
            .is_some_and(|got| ctx.equivalent(&Ty::from(&got), &Ty::from(expected)))
    }
}

/// Wraps `val` in a freshly allocated `SlotRef(Cell(val))`, rooted across GC.
fn wrap_in_slot_ref(w: &mut OSWorker, val: Value) -> Value {
    let mark = w.root_mark();
    let r_val = w.push_root(val);
    let cell = w.alloc_cell_val(w.get_root(r_val));
    let r_cell = w.push_root(cell);
    let sr = w.alloc_slot_ref_val(
        bex2_heap_types::SLOT_REF_CELL,
        w.get_root(r_cell),
        0,
        Value::NULL,
    );
    w.pop_roots_to(mark);
    sr
}

#[allow(clippy::too_many_lines)]
unsafe fn prepare_named_call(
    w: &mut OSWorker,
    f_val: Value,
    args_val: Value,
    allow_coercion: bool,
    expected_ret_ty: Value,
    out: *mut PreparedCallArgs,
) -> *const u8 {
    let Some(mut info) = extract_callable_or_throw(
        w,
        f_val,
        "dynamically",
        "call_dynamic expects a function value",
    ) else {
        return std::ptr::null();
    };

    if info.has_lends {
        let msg = format!(
            "functions with `{}` cannot be called dynamically",
            baml_words::LENDS
        );
        throw_invalid_argument_error(w, &msg, RealizedTy::Never, RealizedTy::Unknown);
        return std::ptr::null();
    }
    if let Some(expected_ret) = read_type_ty(expected_ret_ty)
        && !matches!(expected_ret, RealizedTy::Unknown)
        && !matches!(info.ret, RealizedTy::Unknown)
    {
        let ctx = RuntimeTypeContext::from_worker(w);
        if !ctx.is_subtype(&Ty::from(&info.ret), &Ty::from(&expected_ret)) {
            throw_invalid_argument_error(w, "call_dynamic return type", expected_ret, info.ret);
            return std::ptr::null();
        }
    }

    let mark = w.root_mark();
    let r_args_map = w.push_root(args_val);
    let rooted_meta = root_callable_meta(w, &info);
    let Some(provided) = read_string_map_entries(w, w.get_root(r_args_map)) else {
        w.pop_roots_to(mark);
        throw_user_panic(w, "call_dynamic expects a map<string, unknown> argument");
        return std::ptr::null();
    };
    let provided_rooted: Vec<(String, usize)> = provided
        .into_iter()
        .map(|(k, v)| (k, w.push_root(v)))
        .collect();

    let mut r_final_args: Vec<Option<usize>> = Vec::with_capacity(info.params.len());
    let mut addressable: Vec<String> = Vec::with_capacity(info.params.len());
    let mut owned_keys_to_remove: Vec<String> = Vec::new();
    let mut mut_entries_to_replace: Vec<(String, usize)> = Vec::new();
    let mut matched = 0usize;
    let mut positional_idx = 0usize;

    for param in &info.params {
        if param.ownership == ParamOwnership::Last {
            let msg = format!(
                "functions with `{}` parameters cannot be called dynamically",
                baml_words::LAST
            );
            w.pop_roots_to(mark);
            throw_invalid_argument_error(w, &msg, param.ty.clone(), RealizedTy::Unknown);
            return std::ptr::null();
        }
        let key = match (&param.name, param.mode) {
            (Some(name), _) => Some(name.as_str().to_owned()),
            (None, FunctionParamMode::Required) => Some(format!("$arg{positional_idx}")),
            (None, FunctionParamMode::Optional) => None,
        };
        if param.mode == FunctionParamMode::Required {
            positional_idx += 1;
        }
        let provided_root = key.as_deref().and_then(|k| {
            provided_rooted
                .iter()
                .find(|(pk, _)| pk == k)
                .map(|(_, r)| *r)
        });
        if let Some(k) = &key {
            addressable.push(k.clone());
        }
        match (param.mode, provided_root) {
            (_, Some(r_v)) => {
                let v = w.get_root(r_v);
                let is_slot_ref = unsafe { value_layout(v) } == Some(ObjectLayout::SlotRef);
                let check_val = if is_slot_ref {
                    let loaded = unsafe { crate::slot_ref::slot_ref_load(w, v) };
                    if w.has_exception() {
                        w.pop_roots_to(mark);
                        return std::ptr::null();
                    }
                    loaded
                } else {
                    v
                };
                let r_check = w.push_root(check_val);

                let resolved_root = if param.ownership == ParamOwnership::Mut {
                    if !value_matches_mut_param(w, check_val, &param.ty) {
                        let got = value_concrete_ty(w, check_val).unwrap_or(RealizedTy::Unknown);
                        w.pop_roots_to(mark);
                        throw_invalid_argument_error(
                            w,
                            key.as_deref().unwrap_or(""),
                            param.ty.clone(),
                            got,
                        );
                        return std::ptr::null();
                    }
                    if is_slot_ref {
                        r_v
                    } else {
                        let sr = wrap_in_slot_ref(w, w.get_root(r_check));
                        let r_sr = w.push_root(sr);
                        if let Some(k) = &key {
                            mut_entries_to_replace.push((k.clone(), r_sr));
                        }
                        r_sr
                    }
                } else {
                    let prepared = if allow_coercion {
                        prepare_call_any_argument(w, check_val, &param.ty)
                    } else {
                        value_fits_ty(w, check_val, &param.ty).then_some(check_val)
                    };
                    let Some(prepared) = prepared else {
                        let got = value_concrete_ty(w, check_val).unwrap_or(RealizedTy::Unknown);
                        w.pop_roots_to(mark);
                        throw_invalid_argument_error(
                            w,
                            key.as_deref().unwrap_or(""),
                            param.ty.clone(),
                            got,
                        );
                        return std::ptr::null();
                    };
                    w.push_root(prepared)
                };

                matched += 1;
                if param.ownership == ParamOwnership::Own
                    && let Some(k) = &key
                {
                    owned_keys_to_remove.push(k.clone());
                }
                r_final_args.push(Some(resolved_root));
            }
            (FunctionParamMode::Required, None) => {
                w.pop_roots_to(mark);
                throw_invalid_argument_error(
                    w,
                    key.as_deref().unwrap_or(""),
                    param.ty.clone(),
                    RealizedTy::Never,
                );
                return std::ptr::null();
            }
            (FunctionParamMode::Optional, None) => {
                r_final_args.push(None);
            }
        }
    }

    if matched != provided_rooted.len() {
        let (unknown_key, unknown_val) = provided_rooted
            .iter()
            .find(|(k, _)| !addressable.iter().any(|a| a == k))
            .map_or((String::new(), Value::NULL), |(k, r)| {
                (k.clone(), w.get_root(*r))
            });
        let got = value_concrete_ty(w, unknown_val).unwrap_or(RealizedTy::Unknown);
        let expected = RealizedTy::Function {
            kind: info.closure_kind,
            params: info.params,
            ret: Box::new(info.ret),
            throws: Box::new(info.throws),
            lends: None,
        };
        w.pop_roots_to(mark);
        throw_invalid_argument_error(w, &unknown_key, expected, got);
        return std::ptr::null();
    }

    // Remove entries moved into `own` parameters from `args_map` so remaining map
    // entries stay disjoint from moved values. All values in `r_final_args` and
    // `rooted_meta` are already rooted across GC.
    for key in &owned_keys_to_remove {
        let key_val = w.alloc_string_val(key);
        let _ = unsafe { map_remove(w, w.get_root(r_args_map), key_val) };
        if w.has_exception() {
            w.pop_roots_to(mark);
            return std::ptr::null();
        }
    }

    // Replace entries wrapped into fresh `SlotRef(Cell)` for `mut` parameters
    // in-place (without dropping the pre-call value now owned by the `Cell`), so
    // dropping `args_map` after the call or on unwind loads and drops the `Cell`'s
    // current value rather than double-dropping the stale pre-call value.
    for (key, r_sr) in &mut_entries_to_replace {
        let key_val = w.alloc_string_val(key);
        let cur_map = w.get_root(r_args_map);
        let cur_sr = w.get_root(*r_sr);
        let _ = unsafe { crate::ops::map_replace_existing(w, cur_map, key_val, cur_sr) };
        if w.has_exception() {
            w.pop_roots_to(mark);
            return std::ptr::null();
        }
    }

    reload_callable_meta(w, &mut info, &rooted_meta);
    let mut final_args: Vec<Value> = Vec::with_capacity(info.params.len() + 1);
    if let Some(prefix) = info.prefix_arg {
        final_args.push(prefix);
    }
    for r_opt in r_final_args {
        final_args.push(r_opt.map_or(Value::OMITTED, |r| w.get_root(r)));
    }

    w.pop_roots_to(mark);
    let prepared = write_call_args(w, &final_args, &info.bound_type_args);
    unsafe { out.write(prepared) };
    info.entry
}

/// Dynamic named-argument call preparation (`f.call_dynamic(args, allow_coercion)`).
///
/// Rejects functions with `lends` clauses or `last` parameters, validates named
/// arguments (with optional coercion when `allow_coercion != 0`; `mut` parameters
/// require exact type equivalence and are wrapped in `SlotRef(Cell)`), removes
/// entries consumed by `own` parameters from `args_map`, and prepares `PreparedCallArgs`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn baml_rt_call_dynamic_prepare(
    worker: *mut OSWorker,
    f_hdr: u64,
    f_pay: u64,
    args_hdr: u64,
    args_pay: u64,
    allow_coercion: u8,
    ret_ty_hdr: u64,
    ret_ty_pay: u64,
    out: *mut PreparedCallArgs,
) -> *const u8 {
    let w = unsafe { &mut *worker };
    unsafe {
        prepare_named_call(
            w,
            value_from_parts(f_hdr, f_pay),
            value_from_parts(args_hdr, args_pay),
            allow_coercion != 0,
            value_from_parts(ret_ty_hdr, ret_ty_pay),
            out,
        )
    }
}

/// Direct positional dynamic call preparation for `SharedFunction` / `MutFunction` / `OnceFunction`.
///
/// Rejects functions with `lends` clauses or `last` parameters, validates arity,
/// checks passed argument ownership marks (`Own >= Mut >= Look`), checks types
/// (`value_fits_ty` for `Look`/`Own`, exact type equivalence for `Mut`), unwraps
/// `SlotRef` on `(Mut, Look)` and wraps non-`SlotRef` values in `SlotRef(Cell)`
/// on `(Own, Mut)`, and prepares `PreparedCallArgs`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub unsafe extern "C" fn baml_rt_call_dynamic_positional_prepare(
    worker: *mut OSWorker,
    f_hdr: u64,
    f_pay: u64,
    args_hdr: u64,
    args_pay: u64,
    marks_hdr: u64,
    marks_pay: u64,
    out: *mut PreparedCallArgs,
) -> *const u8 {
    let w = unsafe { &mut *worker };
    let f_val = value_from_parts(f_hdr, f_pay);
    let args_arr = value_from_parts(args_hdr, args_pay);
    let marks_arr = value_from_parts(marks_hdr, marks_pay);

    let Some(mut info) = extract_callable_or_throw(
        w,
        f_val,
        "dynamically",
        "dynamic call expects a function value",
    ) else {
        return std::ptr::null();
    };

    if info.has_lends {
        let msg = format!(
            "functions with `{}` cannot be called dynamically",
            baml_words::LENDS
        );
        throw_invalid_argument_error(w, &msg, RealizedTy::Never, RealizedTy::Unknown);
        return std::ptr::null();
    }

    if unsafe { value_layout(args_arr) } != Some(ObjectLayout::Array) {
        throw_user_panic(w, "dynamic positional call expects an argument array");
        return std::ptr::null();
    }
    let passed_args: Vec<Value> = {
        let arr = value_as_raw_ptr(args_arr).cast::<ArrayObject>();
        let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
        let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
        (0..len)
            .map(|i| unsafe { (*data.add(i)).get_relaxed() })
            .collect()
    };

    let passed_marks: Vec<i64> = if marks_arr.is_null() {
        vec![0; passed_args.len()]
    } else if unsafe { value_layout(marks_arr) } == Some(ObjectLayout::Array) {
        let arr = value_as_raw_ptr(marks_arr).cast::<ArrayObject>();
        let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
        let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
        let mut out_marks = Vec::with_capacity(len);
        for i in 0..len {
            let mv = unsafe { (*data.add(i)).get_relaxed() };
            let Some(m) = mv.as_int() else {
                throw_user_panic(w, "dynamic positional call marks must be int");
                return std::ptr::null();
            };
            out_marks.push(m);
        }
        out_marks
    } else {
        throw_user_panic(w, "dynamic positional call marks must be an array or null");
        return std::ptr::null();
    };

    if passed_marks.len() != passed_args.len() {
        throw_invalid_argument_error(
            w,
            "argument marks length mismatch",
            RealizedTy::Int,
            RealizedTy::Int,
        );
        return std::ptr::null();
    }

    let required_count = info
        .params
        .iter()
        .filter(|p| p.mode == FunctionParamMode::Required)
        .count();
    if passed_args.len() < required_count || passed_args.len() > info.params.len() {
        let expected = RealizedTy::Function {
            kind: info.closure_kind,
            params: info.params,
            ret: Box::new(info.ret),
            throws: Box::new(info.throws),
            lends: None,
        };
        throw_invalid_argument_error(w, "arity mismatch", expected, RealizedTy::Int);
        return std::ptr::null();
    }

    let mark = w.root_mark();
    let rooted_meta = root_callable_meta(w, &info);
    let r_args_arr = w.push_root(args_arr);
    let r_marks_arr = w.push_root(marks_arr);
    let r_args: Vec<usize> = passed_args.iter().map(|&v| w.push_root(v)).collect();
    let mut r_resolved_args: Vec<usize> = Vec::with_capacity(r_args.len());

    for (i, param) in info.params.iter().enumerate() {
        if param.ownership == ParamOwnership::Last {
            let msg = format!(
                "functions with `{}` parameters cannot be called dynamically",
                baml_words::LAST
            );
            w.pop_roots_to(mark);
            throw_invalid_argument_error(w, &msg, param.ty.clone(), RealizedTy::Unknown);
            return std::ptr::null();
        }
        if i >= r_args.len() {
            continue;
        }
        let Ok(mark_u8) = u8::try_from(passed_marks[i]) else {
            w.pop_roots_to(mark);
            throw_invalid_argument_error(
                w,
                "invalid argument mark",
                param.ty.clone(),
                RealizedTy::Int,
            );
            return std::ptr::null();
        };
        if mark_u8 > 3 {
            w.pop_roots_to(mark);
            throw_invalid_argument_error(
                w,
                "invalid argument mark",
                param.ty.clone(),
                RealizedTy::Int,
            );
            return std::ptr::null();
        }
        let passed_mark = param_ownership_from_u8(mark_u8);
        let mark_ok = match (passed_mark, param.ownership) {
            (ParamOwnership::Last, _) | (_, ParamOwnership::Last) => false,
            (ParamOwnership::Own, _) => true,
            (ParamOwnership::Mut, ParamOwnership::Mut | ParamOwnership::Look) => true,
            (ParamOwnership::Look, ParamOwnership::Look) => true,
            _ => false,
        };
        if !mark_ok {
            let arg_label = param
                .name
                .as_ref()
                .map_or_else(|| format!("$arg{i}"), |n| n.as_str().to_owned());
            w.pop_roots_to(mark);
            throw_invalid_argument_error(w, &arg_label, param.ty.clone(), RealizedTy::Unknown);
            return std::ptr::null();
        }

        let arg_val = w.get_root(r_args[i]);
        let is_slot_ref = unsafe { value_layout(arg_val) } == Some(ObjectLayout::SlotRef);
        let check_val = if is_slot_ref {
            let loaded = unsafe { crate::slot_ref::slot_ref_load(w, arg_val) };
            if w.has_exception() {
                w.pop_roots_to(mark);
                return std::ptr::null();
            }
            loaded
        } else {
            arg_val
        };
        let r_check = w.push_root(check_val);

        let type_ok = if param.ownership == ParamOwnership::Mut {
            value_matches_mut_param(w, check_val, &param.ty)
        } else {
            value_fits_ty(w, check_val, &param.ty)
        };
        if !type_ok {
            let got = value_concrete_ty(w, check_val).unwrap_or(RealizedTy::Unknown);
            let arg_label = param
                .name
                .as_ref()
                .map_or_else(|| format!("$arg{i}"), |n| n.as_str().to_owned());
            w.pop_roots_to(mark);
            throw_invalid_argument_error(w, &arg_label, param.ty.clone(), got);
            return std::ptr::null();
        }

        let resolved_root = match (param.ownership == ParamOwnership::Mut, is_slot_ref) {
            // `(Mut, Look)`: pass the dereferenced value rather than a raw `SlotRef`.
            (false, true) => r_check,
            // `(Own, Mut)`: wrap the owned value in a freshly allocated `SlotRef(Cell)`.
            (true, false) => {
                let sr = wrap_in_slot_ref(w, w.get_root(r_check));
                w.push_root(sr)
            }
            _ => r_args[i],
        };
        r_resolved_args.push(resolved_root);
    }

    // Validation succeeded for every argument; signal ownership transfers back to the
    // caller via `marks_arr` (and `args_arr` for `(Own, Mut)` newly-allocated `SlotRef`s)
    // so the caller's post-call/unwind cleanup neither leaks nor double-drops `own` args:
    //   - `-1`: callee took `Own` -> caller skips drop
    //   - `-2`: `(Own, Mut)` -> `args_arr[i]` now holds the `SlotRef(Cell)`; caller loads & drops it
    //   - unchanged (`2`): `(Own, Look)` (or validation failed) -> caller drops original value
    if !w.get_root(r_marks_arr).is_null() {
        for (i, param) in info.params.iter().enumerate().take(r_resolved_args.len()) {
            let Ok(idx_i64) = i64::try_from(i) else {
                continue;
            };
            if param.ownership == ParamOwnership::Own {
                let marks_live = w.get_root(r_marks_arr);
                unsafe { crate::ops::array_set(w, marks_live, idx_i64, Value::int(-1)) };
            } else if param.ownership == ParamOwnership::Mut && passed_marks[i] == 2 {
                let sr = w.get_root(r_resolved_args[i]);
                let args_live = w.get_root(r_args_arr);
                unsafe { crate::ops::array_set(w, args_live, idx_i64, sr) };
                let marks_live = w.get_root(r_marks_arr);
                unsafe { crate::ops::array_set(w, marks_live, idx_i64, Value::int(-2)) };
            }
        }
    }

    reload_callable_meta(w, &mut info, &rooted_meta);

    let mut final_args: Vec<Value> = Vec::with_capacity(info.params.len() + 1);
    if let Some(prefix) = info.prefix_arg {
        final_args.push(prefix);
    }
    for &ra in &r_resolved_args {
        final_args.push(w.get_root(ra));
    }
    for _ in r_resolved_args.len()..info.params.len() {
        final_args.push(Value::OMITTED);
    }

    w.pop_roots_to(mark);
    let prepared = write_call_args(w, &final_args, &info.bound_type_args);
    unsafe { out.write(prepared) };
    info.entry
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_call_any_check_ret(
    worker: *mut OSWorker,
    ret_hdr: u64,
    ret_pay: u64,
    expected_hdr: u64,
    expected_pay: u64,
) {
    let w = unsafe { &mut *worker };
    let ret_val = value_from_parts(ret_hdr, ret_pay);
    let expected_val = value_from_parts(expected_hdr, expected_pay);
    let Some(expected_ty) = read_type_ty(expected_val) else {
        return;
    };
    if matches!(expected_ty, RealizedTy::Unknown) {
        return;
    }
    if !value_fits_ty(w, ret_val, &expected_ty) {
        let got = value_concrete_ty(w, ret_val).unwrap_or(RealizedTy::Unknown);
        crate::owned_value::OwnedValue::new(ret_val)
            .drop_with(&mut crate::owned_value::worker_drop_sink(w));
        throw_invalid_argument_error(w, "call_dynamic return value", expected_ty, got);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_realized_func(
    worker: *mut OSWorker,
    raw_fn_ptr: *const RawFunctionObject,
    ta_ptr: *const Value,
    nta: usize,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
    let w = unsafe { &mut *worker };
    let Some(raw_nn) = NonNull::new(raw_fn_ptr.cast_mut().cast::<()>()) else {
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let raw_fn = unsafe { ThinPtr::<RawFunctionObject>::from_addr(raw_nn) };
    let ta_slice = if nta == 0 || ta_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ta_ptr, nta) }
    };
    let unknown_ty = w.sentinels().unknown_type;
    #[allow(clippy::cast_possible_truncation)]
    let expected_ta_len = unsafe { raw_fn.as_ref().type_args.len() as usize };
    let mut type_args: Vec<ThinPtr<TypeObject>> = ta_slice
        .iter()
        .take(expected_ta_len)
        .map(|&tv| {
            if unsafe { value_layout(tv) } == Some(ObjectLayout::Type) {
                let p = value_as_raw_ptr(tv);
                unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(p.cast())) }
            } else {
                unknown_ty
            }
        })
        .collect();
    let bound_len = type_args.len();
    if type_args.len() < expected_ta_len {
        type_args.resize(expected_ta_len, unknown_ty);
    }
    let val =
        unsafe { alloc_realized_fn_val(w, raw_fn.as_ref().entry, raw_fn, &type_args, bound_len) };
    unsafe { write_out(out, val) };
}

fn decode_call_layout(bytes: &[u8]) -> Option<CallLayout> {
    let count = u32::from_le_bytes(bytes.get(0..4)?.try_into().ok()?) as usize;
    let mut pos = 4usize;
    let mut slots = Vec::with_capacity(count);
    for _ in 0..count {
        let tag = *bytes.get(pos)?;
        pos += 1;
        match tag {
            0 => slots.push(None),
            1 => {
                let nlen = u32::from_le_bytes(bytes.get(pos..pos + 4)?.try_into().ok()?) as usize;
                pos += 4;
                let name = std::str::from_utf8(bytes.get(pos..pos + nlen)?).ok()?;
                pos += nlen;
                slots.push(Some(Name::new(name)));
            }
            _ => return None,
        }
    }
    Some(CallLayout(slots))
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn baml_rt_call_value_prepare(
    worker: *mut OSWorker,
    callee_hdr: u64,
    callee_pay: u64,
    args_ptr: *const Value,
    argc: usize,
    layout_ptr: *const u8,
    layout_len: usize,
    out: *mut PreparedCallArgs,
) -> *const u8 {
    let w = unsafe { &mut *worker };
    let callee_val = value_from_parts(callee_hdr, callee_pay);
    let layout_bytes = if layout_ptr.is_null() || layout_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(layout_ptr, layout_len) }
    };
    let Some(caller_layout) = decode_call_layout(layout_bytes) else {
        throw_user_panic(w, "CallValue: invalid encoded CallLayout");
        return std::ptr::null();
    };
    let args = if argc == 0 || args_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(args_ptr, argc) }
    };
    match unsafe { prepare_call_value(w, callee_val, &caller_layout, args) } {
        Some((entry, prepared)) => {
            unsafe { out.write(prepared) };
            entry
        }
        None => std::ptr::null(),
    }
}

/// Resolves `callee_val` to its trampoline and orders `args`, given in
/// `caller_layout`, as it expects them. Returns `None` after throwing. Never
/// collects.
pub(crate) unsafe fn prepare_call_value(
    w: &mut OSWorker,
    callee_val: Value,
    caller_layout: &CallLayout,
    args: &[Value],
) -> Option<(*const u8, PreparedCallArgs)> {
    let Some(obj_layout) = (unsafe { value_layout(callee_val) }) else {
        throw_user_panic(w, "CallValue: value is not callable");
        return None;
    };
    let raw = value_as_raw_ptr(callee_val);

    let (entry, prefix_arg, target_layout, bound_ta) = match obj_layout {
        ObjectLayout::RawFunction => {
            let fn_ptr = unsafe {
                ThinPtr::<RawFunctionObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let func = unsafe { fn_ptr.as_ref() };
            (
                func.entry.as_ptr().as_ptr().cast_const(),
                None,
                fn_call_layout(&func, 0),
                Vec::new(),
            )
        }
        ObjectLayout::RealizedFunction => {
            let rf = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let rf_ref = unsafe { rf.as_ref() };
            let func = unsafe { rf_ref.function().as_ref() };
            (
                rf_ref.entry().as_ptr().as_ptr().cast_const(),
                None,
                fn_call_layout(&func, 0),
                rf_ref.type_args().to_vec(),
            )
        }
        ObjectLayout::BoundMethod => {
            let bm = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let bm_ref = unsafe { bm.as_ref() };
            let func = unsafe { bm_ref.function().as_ref() };
            (
                bm_ref.entry().as_ptr().as_ptr().cast_const(),
                Some(*bm_ref.receiver()),
                fn_call_layout(&func, 1),
                bm_ref.type_args().to_vec(),
            )
        }
        ObjectLayout::Closure => {
            let cl =
                unsafe { ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cl_ref = unsafe { cl.as_ref() };
            let func = unsafe { cl_ref.function().as_ref() };
            // Closure trampolines read inline captured `TypeObject`s when `nta == 0`.
            (
                cl_ref.entry().as_ptr().as_ptr().cast_const(),
                Some(callee_val),
                fn_call_layout(&func, 0),
                Vec::new(),
            )
        }
        ObjectLayout::HostClosure => {
            let hc = unsafe {
                ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let hc_ref = unsafe { hc.as_ref() };
            (
                hc_ref.entry().as_ptr().as_ptr().cast_const(),
                Some(callee_val),
                CallLayout::positional(hc_ref.params().len()),
                Vec::new(),
            )
        }
        _ => {
            throw_user_panic(w, "CallValue: value is not callable");
            return None;
        }
    };

    let mapping = match caller_layout.map_to(&target_layout) {
        Ok(m) => m,
        Err(err) => {
            throw_user_panic(w, &err.to_string());
            return None;
        }
    };

    let mut final_args = Vec::with_capacity(usize::from(prefix_arg.is_some()) + mapping.len());
    if let Some(p) = prefix_arg {
        final_args.push(p);
    }
    for slot_opt in mapping {
        final_args.push(
            slot_opt
                .and_then(|idx| args.get(idx).copied())
                .unwrap_or(Value::OMITTED),
        );
    }

    let prepared = write_call_args(w, &final_args, &bound_ta);
    Some((entry, prepared))
}

/// Prepares a `Terminator::VirtualCall` carrying a non-trivial `CallLayout`
/// (named/optional slots) for scheduler-safe `call_indirect` dispatch.
///
/// Resolves `(args[self_arg], iface<iface_args>, method_idx)` to the concrete
/// target `RawFunctionObject` and its realized impl/default `frame` type args,
/// remaps `args` from `caller_layout` onto the target's parameter layout (filling
/// omitted optionals with `Value::OMITTED`), appends `method_ta`, writes the
/// slices into `worker.ext.call_args` (`out`), and returns the target's
/// `TrampolineFn` pointer (or null on exception).
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub unsafe extern "C" fn baml_rt_virtual_call_prepare(
    worker: *mut OSWorker,
    iface_ptr_raw: *const std::ffi::c_void,
    iface_args_ptr: *const Value,
    n_iface_args: usize,
    method_idx: u32,
    self_arg: usize,
    method_ta_ptr: *const Value,
    n_method_ta: usize,
    args_ptr: *const Value,
    argc: usize,
    layout_ptr: *const u8,
    layout_len: usize,
    out: *mut PreparedCallArgs,
) -> *const u8 {
    let w = unsafe { &mut *worker };
    let layout_bytes = if layout_ptr.is_null() || layout_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(layout_ptr, layout_len) }
    };
    let Some(caller_layout) = decode_call_layout(layout_bytes) else {
        throw_user_panic(w, "VirtualCall: invalid encoded CallLayout");
        return std::ptr::null();
    };
    let args = if argc == 0 || args_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(args_ptr, argc) }
    };
    let Some(&recv) = args.get(self_arg) else {
        throw_user_panic(
            w,
            &format!("VirtualCallError: self_arg {self_arg} out of bounds for {argc} args"),
        );
        return std::ptr::null();
    };
    let Some(iface_nn) = NonNull::new(iface_ptr_raw.cast_mut().cast::<()>()) else {
        throw_user_panic(
            w,
            &format!("VirtualCallError: no implementation of `<null>` method #{method_idx}"),
        );
        return std::ptr::null();
    };
    let iface_ptr = unsafe { ThinPtr::<bex2_heap_types::InterfaceObject>::from_addr(iface_nn) };

    let iface_arg_slice = if n_iface_args == 0 || iface_args_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(iface_args_ptr, n_iface_args) }
    };
    let mut iface_args = Vec::with_capacity(iface_arg_slice.len());
    for &av in iface_arg_slice {
        iface_args.push(read_type_ty(av).unwrap_or(RealizedTy::Unknown));
    }

    let method_ta_slice = if n_method_ta == 0 || method_ta_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(method_ta_ptr, n_method_ta) }
    };

    let self_ty = value_concrete_ty(w, recv).unwrap_or(RealizedTy::Unknown);
    let ctx = RuntimeTypeContext::from_worker(w);
    let Some((raw_fn, frame)) =
        ctx.resolve_virtual_method(&self_ty, iface_ptr, &iface_args, method_idx)
    else {
        let iface_name: &str = unsafe { iface_ptr.as_ref().name() };
        throw_user_panic(
            w,
            &format!("VirtualCallError: no implementation of `{iface_name}` method #{method_idx}"),
        );
        return std::ptr::null();
    };

    let func = unsafe { raw_fn.as_ref() };
    let entry = func.entry.as_ptr().as_ptr().cast_const();
    let target_layout = fn_call_layout(&func, 0);
    let mapping = match caller_layout.map_to(&target_layout) {
        Ok(m) => m,
        Err(err) => {
            throw_user_panic(w, &err.to_string());
            return std::ptr::null();
        }
    };

    let (final_args, final_type_args) = if frame.is_empty() {
        let mut final_args = Vec::with_capacity(mapping.len());
        for slot_opt in mapping {
            final_args.push(
                slot_opt
                    .and_then(|idx| args.get(idx).copied())
                    .unwrap_or(Value::OMITTED),
            );
        }
        (final_args, method_ta_slice.to_vec())
    } else {
        let mark = w.root_mark();
        let arg_roots: Vec<usize> = args.iter().map(|&v| w.push_root(v)).collect();
        let mta_roots: Vec<usize> = method_ta_slice.iter().map(|&v| w.push_root(v)).collect();
        let mut frame_roots = Vec::with_capacity(frame.len());
        for ty in frame {
            let tv =
                if let Some(sp) = crate::ops::sentinel_type_ptr_for_realized(w.sentinels(), &ty) {
                    unsafe { Value::object(bex2_abi::TAG_OBJ_TYPE, sp.cast::<Object>()) }
                } else {
                    alloc_type_val(w, ty)
                };
            frame_roots.push(w.push_root(tv));
        }

        let mut final_args = Vec::with_capacity(mapping.len());
        for slot_opt in mapping {
            final_args.push(
                slot_opt
                    .and_then(|idx| arg_roots.get(idx).map(|&r| w.get_root(r)))
                    .unwrap_or(Value::OMITTED),
            );
        }
        let mut final_type_args = Vec::with_capacity(frame_roots.len() + mta_roots.len());
        for &r in &frame_roots {
            final_type_args.push(w.get_root(r));
        }
        for &r in &mta_roots {
            final_type_args.push(w.get_root(r));
        }
        w.pop_roots_to(mark);
        (final_args, final_type_args)
    };

    let prepared = write_call_args_vals(w, &final_args, &final_type_args);
    unsafe { out.write(prepared) };
    entry
}

/// Returns the bound type arguments of a `RealizedFunctionObject` or `BoundMethodObject` as
/// a slice of type `Value`s for a trampoline (length 0 for any other callee). Never allocates
/// on the GC heap. The slice is valid until this worker prepares its next indirect call or
/// collects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_callable_type_args(
    worker: *mut OSWorker,
    callee_hdr: u64,
    callee_pay: u64,
    out_len: *mut usize,
) -> *const Value {
    let w = unsafe { &mut *worker };
    let callee_val = value_from_parts(callee_hdr, callee_pay);
    let raw = value_as_raw_ptr(callee_val);
    let prepared = match unsafe { value_layout(callee_val) } {
        Some(ObjectLayout::RealizedFunction) => {
            let rf = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            write_call_args(w, &[], unsafe { rf.as_ref() }.type_args())
        }
        Some(ObjectLayout::BoundMethod) => {
            let bm = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            write_call_args(w, &[], unsafe { bm.as_ref() }.type_args())
        }
        _ => write_call_args(w, &[], &[]),
    };
    unsafe { *out_len = bex2_heap_types::usize_from_u64(prepared.type_arg_count) };
    prepared.type_args.get()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_make_virtual_func(
    worker: *mut OSWorker,
    self_ty_hdr: u64,
    self_ty_pay: u64,
    iface_ptr_raw: *const std::ffi::c_void,
    iface_args_ptr: *const Value,
    n_iface_args: usize,
    method_idx: u32,
    method_ta_ptr: *const Value,
    n_method_ta: usize,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
    let w = unsafe { &mut *worker };
    let self_ty_val = value_from_parts(self_ty_hdr, self_ty_pay);
    let Some(self_ty) = read_type_ty(self_ty_val) else {
        throw_user_panic(w, "MakeVirtualFunction: invalid self type operand");
        return;
    };
    let Some(iface_nn) = NonNull::new(iface_ptr_raw.cast_mut().cast::<()>()) else {
        throw_user_panic(w, "MakeVirtualFunction: null interface pointer");
        return;
    };
    let iface_ptr = unsafe { ThinPtr::<bex2_heap_types::InterfaceObject>::from_addr(iface_nn) };

    let iface_arg_slice = if n_iface_args == 0 || iface_args_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(iface_args_ptr, n_iface_args) }
    };
    let mut iface_args = Vec::with_capacity(iface_arg_slice.len());
    for &av in iface_arg_slice {
        iface_args.push(read_type_ty(av).unwrap_or(RealizedTy::Unknown));
    }

    let method_ta_slice = if n_method_ta == 0 || method_ta_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(method_ta_ptr, n_method_ta) }
    };
    let mut method_tas = Vec::with_capacity(method_ta_slice.len());
    for &tv in method_ta_slice {
        method_tas.push(read_type_ty(tv).unwrap_or(RealizedTy::Unknown));
    }

    let ctx = RuntimeTypeContext::from_worker(w);
    let Some((raw_fn, mut frame)) =
        ctx.resolve_virtual_method(&self_ty, iface_ptr, &iface_args, method_idx)
    else {
        let iface_name: &str = unsafe { iface_ptr.as_ref().name() };
        throw_user_panic(
            w,
            &format!(
                "MakeVirtualFunction: no implementation of `{iface_name}` method #{method_idx} for `{self_ty}`"
            ),
        );
        return;
    };
    frame.extend(method_tas);

    let expected_ta = usize::try_from(unsafe { raw_fn.as_ref().type_args.len() }).unwrap_or(0);
    if expected_ta == 0 {
        let val = unsafe { Value::object(TAG_OBJ_FUNCTION, raw_fn.cast::<Object>()) };
        unsafe { write_out(out, val) };
        return;
    }

    let mark = w.root_mark();
    let mut ta_roots = Vec::with_capacity(expected_ta);
    for i in 0..expected_ta {
        let ty = frame.get(i).cloned().unwrap_or(RealizedTy::Unknown);
        let tv = alloc_type_val(w, ty);
        ta_roots.push(w.push_root(tv));
    }
    let unknown_ty = w.sentinels().unknown_type;
    let ta_ptrs: Vec<ThinPtr<TypeObject>> = ta_roots
        .iter()
        .map(|&r| {
            let tv = w.get_root(r);
            if unsafe { value_layout(tv) } == Some(ObjectLayout::Type) {
                let p = value_as_raw_ptr(tv);
                unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(p.cast())) }
            } else {
                unknown_ty
            }
        })
        .collect();
    let val = unsafe {
        alloc_realized_fn_val(
            w,
            raw_fn.as_ref().entry,
            raw_fn,
            &ta_ptrs,
            frame.len().min(expected_ta),
        )
    };
    w.pop_roots_to(mark);
    unsafe { write_out(out, val) };
}

fn receiver_type_args(w: &OSWorker, receiver: Value) -> Vec<RealizedTy<TypeHead>> {
    match value_concrete_ty(w, receiver) {
        Some(RealizedTy::Class(_, args)) => args.into_vec(),
        Some(RealizedTy::List(elem)) => vec![*elem],
        Some(RealizedTy::Map { key, value }) => vec![*key, *value],
        Some(RealizedTy::Future(ok, err)) => vec![*ok, *err],
        _ => Vec::new(),
    }
}

/// `Rvalue::SatisfiesBound`: checks whether `ty_val` is a concrete type (in
/// canonical form) that implements interface `bound_val` (with its generic args
/// and pinned associated types). Zero allocations.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_satisfies_bound(
    worker: *mut OSWorker,
    ty_hdr: u64,
    ty_pay: u64,
    bound_hdr: u64,
    bound_pay: u64,
) -> u8 {
    let w = unsafe { &*worker };
    let ty_val = value_from_parts(ty_hdr, ty_pay);
    let bound_val = value_from_parts(bound_hdr, bound_pay);
    let Some(ty) = read_type_ty(ty_val) else {
        return 0;
    };
    let Some(RealizedTy::Interface(iface_head, iface_args, iface_assoc)) = read_type_ty(bound_val)
    else {
        return 0;
    };
    let ctx = RuntimeTypeContext::from_worker(w);
    if !baml_type::normalize::normalize(ty.as_ty(), &ctx).is_concrete() {
        return 0;
    }
    u8::from(ctx.type_implements(&ty, iface_head, &iface_args, &iface_assoc))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_bound_method_typed(
    worker: *mut OSWorker,
    raw_fn_ptr: *const RawFunctionObject,
    recv_hdr: u64,
    recv_pay: u64,
    ta_ptr: *const Value,
    nta: usize,
    use_receiver_tas: u8,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
    let w = unsafe { &mut *worker };
    let Some(raw_nn) = NonNull::new(raw_fn_ptr.cast_mut().cast::<()>()) else {
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let raw_fn = unsafe { ThinPtr::<RawFunctionObject>::from_addr(raw_nn) };
    let expected_ta = usize::try_from(unsafe { raw_fn.as_ref().type_args.len() }).unwrap_or(0);
    let recv = value_from_parts(recv_hdr, recv_pay);

    let mark = w.root_mark();
    let r_recv = w.push_root(recv);
    let unknown_ty = w.sentinels().unknown_type;

    let mut ta_roots: Vec<usize> = Vec::with_capacity(expected_ta);
    if use_receiver_tas != 0 {
        let recv_tas = receiver_type_args(w, w.get_root(r_recv));
        for ty in recv_tas.into_iter().take(expected_ta) {
            let tv = alloc_type_val(w, ty);
            ta_roots.push(w.push_root(tv));
        }
    } else if nta > 0 && !ta_ptr.is_null() {
        let slice = unsafe { std::slice::from_raw_parts(ta_ptr, nta) };
        for &tv in slice.iter().take(expected_ta) {
            ta_roots.push(w.push_root(tv));
        }
    }

    let mut ta_ptrs: Vec<ThinPtr<TypeObject>> = Vec::with_capacity(expected_ta);
    for &r in &ta_roots {
        let tv = w.get_root(r);
        let ptr = if unsafe { value_layout(tv) } == Some(ObjectLayout::Type) {
            let p = value_as_raw_ptr(tv);
            unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(p.cast())) }
        } else {
            unknown_ty
        };
        ta_ptrs.push(ptr);
    }
    let bound_len = ta_ptrs.len();
    while ta_ptrs.len() < expected_ta {
        ta_ptrs.push(unknown_ty);
    }

    let live_recv = w.get_root(r_recv);
    let val = unsafe {
        alloc_bound_method_val(
            w,
            raw_fn.as_ref().entry,
            raw_fn,
            live_recv,
            &ta_ptrs,
            bound_len,
        )
    };
    w.pop_roots_to(mark);
    unsafe { write_out(out, val) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_make_virtual_bound_method(
    worker: *mut OSWorker,
    recv_hdr: u64,
    recv_pay: u64,
    iface_ptr_raw: *const std::ffi::c_void,
    iface_args_ptr: *const Value,
    n_iface_args: usize,
    method_idx: u32,
    method_ta_ptr: *const Value,
    n_method_ta: usize,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
    let w = unsafe { &mut *worker };
    let recv = value_from_parts(recv_hdr, recv_pay);
    let Some(self_ty) = value_concrete_ty(w, recv) else {
        throw_user_panic(
            w,
            "MakeVirtualBoundMethod: receiver has no concrete BAML type",
        );
        return;
    };
    let Some(iface_nn) = NonNull::new(iface_ptr_raw.cast_mut().cast::<()>()) else {
        throw_user_panic(w, "MakeVirtualBoundMethod: null interface pointer");
        return;
    };
    let iface_ptr = unsafe { ThinPtr::<bex2_heap_types::InterfaceObject>::from_addr(iface_nn) };

    let iface_arg_slice = if n_iface_args == 0 || iface_args_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(iface_args_ptr, n_iface_args) }
    };
    let mut iface_args = Vec::with_capacity(iface_arg_slice.len());
    for &av in iface_arg_slice {
        iface_args.push(read_type_ty(av).unwrap_or(RealizedTy::Unknown));
    }

    let method_ta_slice = if n_method_ta == 0 || method_ta_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(method_ta_ptr, n_method_ta) }
    };
    let mut method_tas = Vec::with_capacity(method_ta_slice.len());
    for &tv in method_ta_slice {
        method_tas.push(read_type_ty(tv).unwrap_or(RealizedTy::Unknown));
    }

    let ctx = RuntimeTypeContext::from_worker(w);
    let Some((raw_fn, mut frame)) =
        ctx.resolve_virtual_method(&self_ty, iface_ptr, &iface_args, method_idx)
    else {
        let iface_name: &str = unsafe { iface_ptr.as_ref().name() };
        throw_user_panic(
            w,
            &format!(
                "MakeVirtualBoundMethod: no implementation of `{iface_name}` method #{method_idx} for `{self_ty}`"
            ),
        );
        return;
    };
    frame.extend(method_tas);

    let expected_ta = usize::try_from(unsafe { raw_fn.as_ref().type_args.len() }).unwrap_or(0);
    let mark = w.root_mark();
    let r_recv = w.push_root(recv);
    let mut ta_roots = Vec::with_capacity(expected_ta);
    for i in 0..expected_ta {
        let ty = frame.get(i).cloned().unwrap_or(RealizedTy::Unknown);
        let tv = alloc_type_val(w, ty);
        ta_roots.push(w.push_root(tv));
    }
    let unknown_ty = w.sentinels().unknown_type;
    let ta_ptrs: Vec<ThinPtr<TypeObject>> = ta_roots
        .iter()
        .map(|&r| {
            let tv = w.get_root(r);
            if unsafe { value_layout(tv) } == Some(ObjectLayout::Type) {
                let p = value_as_raw_ptr(tv);
                unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(p.cast())) }
            } else {
                unknown_ty
            }
        })
        .collect();
    let bound_len = frame.len().min(expected_ta);
    let live_recv = w.get_root(r_recv);
    let val = unsafe {
        alloc_bound_method_val(
            w,
            raw_fn.as_ref().entry,
            raw_fn,
            live_recv,
            &ta_ptrs,
            bound_len,
        )
    };
    w.pop_roots_to(mark);
    unsafe { write_out(out, val) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_specialize_callable(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    ta_ptr: *const Value,
    nta: usize,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
    let w = unsafe { &mut *worker };
    let val = value_from_parts(val_hdr, val_pay);
    if nta == 0 || ta_ptr.is_null() {
        unsafe { write_out(out, val) };
        return;
    }
    let new_ta_slice = unsafe { std::slice::from_raw_parts(ta_ptr, nta) };
    let Some(layout) = (unsafe { value_layout(val) }) else {
        throw_user_panic(w, "MakeGenericFunctionFromValue: value is not callable");
        return;
    };
    let raw = value_as_raw_ptr(val);
    let unknown_ty = w.sentinels().unknown_type;

    let mark = w.root_mark();
    let new_ta_roots: Vec<usize> = new_ta_slice.iter().map(|&tv| w.push_root(tv)).collect();
    let resolve_ta = |w: &OSWorker, r: usize| -> ThinPtr<TypeObject> {
        let tv = w.get_root(r);
        if unsafe { value_layout(tv) } == Some(ObjectLayout::Type) {
            let p = value_as_raw_ptr(tv);
            unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(p.cast())) }
        } else {
            unknown_ty
        }
    };

    let merge_tas = |existing: &[ThinPtr<TypeObject>],
                     callee_layout: CalleeLayout,
                     expected_ta: usize,
                     w: &OSWorker|
     -> (Vec<ThinPtr<TypeObject>>, usize) {
        let prefix_len = callee_layout
            .bound_tas()
            .unwrap_or_else(|| expected_ta.saturating_sub(new_ta_roots.len()))
            .min(existing.len());
        let mut ta_ptrs: Vec<ThinPtr<TypeObject>> = Vec::with_capacity(expected_ta);
        ta_ptrs.extend_from_slice(&existing[..prefix_len]);
        for &r in &new_ta_roots {
            if ta_ptrs.len() < expected_ta {
                ta_ptrs.push(resolve_ta(w, r));
            }
        }
        let bound_len = ta_ptrs.len();
        ta_ptrs.resize(expected_ta, unknown_ty);
        (ta_ptrs, bound_len)
    };

    let result = match layout {
        ObjectLayout::RawFunction => {
            let raw_fn = unsafe {
                ThinPtr::<RawFunctionObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let expected_ta =
                usize::try_from(unsafe { raw_fn.as_ref().type_args.len() }).unwrap_or(0);
            let mut ta_ptrs: Vec<ThinPtr<TypeObject>> = new_ta_roots
                .iter()
                .take(expected_ta)
                .map(|&r| resolve_ta(w, r))
                .collect();
            let bound_len = ta_ptrs.len();
            ta_ptrs.resize(expected_ta, unknown_ty);
            unsafe { alloc_realized_fn_val(w, raw_fn.as_ref().entry, raw_fn, &ta_ptrs, bound_len) }
        }
        ObjectLayout::RealizedFunction => {
            let rf = unsafe {
                ThinPtr::<RealizedFunctionObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let rf_ref = unsafe { rf.as_ref() };
            let (raw_fn, entry) = (*rf_ref.function(), *rf_ref.entry());
            let expected_ta =
                usize::try_from(unsafe { raw_fn.as_ref().type_args.len() }).unwrap_or(0);
            let (ta_ptrs, bound_len) =
                merge_tas(rf_ref.type_args(), *rf_ref.layout(), expected_ta, w);
            unsafe { alloc_realized_fn_val(w, entry, raw_fn, &ta_ptrs, bound_len) }
        }
        ObjectLayout::BoundMethod => {
            let bm = unsafe {
                ThinPtr::<BoundMethodObject>::from_addr(NonNull::new_unchecked(raw.cast()))
            };
            let bm_ref = unsafe { bm.as_ref() };
            let (raw_fn, entry, recv) = (*bm_ref.function(), *bm_ref.entry(), *bm_ref.receiver());
            let expected_ta =
                usize::try_from(unsafe { raw_fn.as_ref().type_args.len() }).unwrap_or(0);
            let (ta_ptrs, bound_len) =
                merge_tas(bm_ref.type_args(), *bm_ref.layout(), expected_ta, w);
            unsafe { alloc_bound_method_val(w, entry, raw_fn, recv, &ta_ptrs, bound_len) }
        }
        ObjectLayout::Closure => {
            let cl =
                unsafe { ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cl_ref = unsafe { cl.as_ref() };
            let (raw_fn, entry, clo_layout) =
                (*cl_ref.function(), *cl_ref.entry(), *cl_ref.layout());
            let func_ref = unsafe { raw_fn.as_ref() };
            let total_ta = usize::try_from(func_ref.type_args.len()).unwrap_or(0);
            let cap_count = func_ref.capture_count as usize;
            let captures = cl_ref.captures();
            let existing: Vec<ThinPtr<TypeObject>> = captures
                .iter()
                .take(total_ta)
                .map(|c| unsafe { c.generic })
                .collect();
            let (ta_ptrs, bound_len) = merge_tas(&existing, clo_layout, total_ta, w);
            let cell_ptrs: Vec<ThinPtr<bex2_heap_types::CellObject>> = captures
                .iter()
                .skip(total_ta)
                .take(cap_count)
                .map(|c| unsafe { c.cell })
                .collect();
            let new_clo = unsafe {
                w.alloc_closure_with_entry(
                    clo_layout.with_bound_tas(bound_len),
                    entry,
                    raw_fn,
                    &ta_ptrs,
                    &cell_ptrs,
                )
            };
            unsafe { Value::object(TAG_OBJ_FUNCTION, new_clo.cast::<Object>()) }
        }
        _ => {
            w.pop_roots_to(mark);
            throw_user_panic(w, "MakeGenericFunctionFromValue: value is not callable");
            return;
        }
    };

    w.pop_roots_to(mark);
    unsafe { write_out(out, result) };
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use bex2_abi::{
        OSWorker, StaticFuncDesc, StaticInterfaceDesc, StaticLangPackage, StaticPackageDesc,
        StaticPackageKind, StaticParamDesc, StaticProgramMetadata, StaticRuntimeTables,
        StaticTypeDesc, StaticWellKnown, value_to_parts,
    };
    use bex2_heap::StackMaps;
    use bex2_heap_types::{
        AbiMutPtr, AbiPtr, CLOSURE_KIND_MUT, CLOSURE_KIND_ONCE, CLOSURE_KIND_SHARED,
        PARAM_OWNERSHIP_LAST, PARAM_OWNERSHIP_LOOK, PARAM_OWNERSHIP_MUT, PARAM_OWNERSHIP_OWN,
    };

    use super::*;
    use crate::{
        ops::map_has,
        static_materialize::{MaterializedProgram, materialize_static_metadata},
    };

    unsafe extern "C" fn dummy_trampoline(
        _worker: *mut std::ffi::c_void,
        _args: *const Value,
        _arg_count: usize,
        _out: *mut Value,
        _type_args: *const Value,
        _type_arg_count: usize,
    ) {
    }

    struct TestEnv {
        worker: Box<OSWorker>,
        prog: *mut MaterializedProgram,
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            unsafe {
                self.worker.runtime().set_static_program(ptr::null_mut());
                let boxed = Box::from_raw(self.prog);
                boxed.release();
            }
        }
    }

    fn build_test_env() -> TestEnv {
        let worker =
            OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

        let meta = StaticProgramMetadata {
            root_package_idx: 0,
            packages: vec![StaticPackageDesc {
                kind: StaticPackageKind::Language(StaticLangPackage::Reflect),
                name: "reflect".to_owned(),
                version: "0.0.0".to_owned(),
                edges: Vec::new(),
                surface: None,
            }],
            classes: Vec::new(),
            enums: Vec::new(),
            interfaces: vec![
                StaticInterfaceDesc {
                    pkg_idx: 0,
                    name: "AnyFunction".to_owned(),
                    type_tag: 1000,
                    ..StaticInterfaceDesc::default()
                },
                StaticInterfaceDesc {
                    pkg_idx: 0,
                    name: baml_words::SHARED_FUNCTION.to_owned(),
                    type_tag: 1001,
                    ..StaticInterfaceDesc::default()
                },
                StaticInterfaceDesc {
                    pkg_idx: 0,
                    name: baml_words::MUT_FUNCTION.to_owned(),
                    type_tag: 1002,
                    ..StaticInterfaceDesc::default()
                },
                StaticInterfaceDesc {
                    pkg_idx: 0,
                    name: baml_words::ONCE_FUNCTION.to_owned(),
                    type_tag: 1003,
                    ..StaticInterfaceDesc::default()
                },
            ],
            type_aliases: Vec::new(),
            types: vec![
                StaticTypeDesc::Int,                                                   // 0: int
                StaticTypeDesc::Float,                                                 // 1: float
                StaticTypeDesc::String,                                                // 2: string
                StaticTypeDesc::Never,                                                 // 3: never
                StaticTypeDesc::Union(vec![0, 2]), // 4: int | string
                StaticTypeDesc::Interface(0, vec![], vec![]), // 5: AnyFunction
                StaticTypeDesc::Interface(1, vec![], vec![]), // 6: SharedFunction
                StaticTypeDesc::Interface(2, vec![], vec![]), // 7: MutFunction
                StaticTypeDesc::Interface(3, vec![], vec![]), // 8: OnceFunction
                StaticTypeDesc::Interface(1, vec![], vec![("Returns".to_owned(), 0)]), // 9: SharedFunction<Returns = int>
            ],
            functions: vec![
                // 0: Shared (x: float, own y: string) -> int
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "f_shared".to_owned(),
                    entry_fn_ptr_idx: 0,
                    is_free_export: true,
                    closure_kind: CLOSURE_KIND_SHARED,
                    has_lends: false,
                    params: vec![
                        StaticParamDesc {
                            name: "x".to_owned(),
                            is_kwarg: false,
                            ownership: PARAM_OWNERSHIP_LOOK,
                            ty_idx: 1,
                        },
                        StaticParamDesc {
                            name: "y".to_owned(),
                            is_kwarg: false,
                            ownership: PARAM_OWNERSHIP_OWN,
                            ty_idx: 2,
                        },
                    ],
                    ret_ty_idx: Some(0),
                    throws_ty_idx: Some(3),
                    ..StaticFuncDesc::default()
                },
                // 1: Mut (mut a: int, b: int | string) -> string
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "f_mut".to_owned(),
                    entry_fn_ptr_idx: 0,
                    is_free_export: true,
                    closure_kind: CLOSURE_KIND_MUT,
                    has_lends: false,
                    params: vec![
                        StaticParamDesc {
                            name: "a".to_owned(),
                            is_kwarg: false,
                            ownership: PARAM_OWNERSHIP_MUT,
                            ty_idx: 0,
                        },
                        StaticParamDesc {
                            name: "b".to_owned(),
                            is_kwarg: false,
                            ownership: PARAM_OWNERSHIP_LOOK,
                            ty_idx: 4,
                        },
                    ],
                    ret_ty_idx: Some(2),
                    throws_ty_idx: Some(3),
                    ..StaticFuncDesc::default()
                },
                // 2: Once (mut u: int | string) -> int
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "f_once".to_owned(),
                    entry_fn_ptr_idx: 0,
                    is_free_export: true,
                    closure_kind: CLOSURE_KIND_ONCE,
                    has_lends: false,
                    params: vec![StaticParamDesc {
                        name: "u".to_owned(),
                        is_kwarg: false,
                        ownership: PARAM_OWNERSHIP_MUT,
                        ty_idx: 4,
                    }],
                    ret_ty_idx: Some(0),
                    throws_ty_idx: Some(3),
                    ..StaticFuncDesc::default()
                },
                // 3: has_lends = true
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "f_lends".to_owned(),
                    entry_fn_ptr_idx: 0,
                    is_free_export: true,
                    closure_kind: CLOSURE_KIND_SHARED,
                    has_lends: true,
                    params: vec![StaticParamDesc {
                        name: "x".to_owned(),
                        is_kwarg: false,
                        ownership: PARAM_OWNERSHIP_LOOK,
                        ty_idx: 0,
                    }],
                    ret_ty_idx: Some(0),
                    throws_ty_idx: Some(3),
                    ..StaticFuncDesc::default()
                },
                // 4: has Last param
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "f_last".to_owned(),
                    entry_fn_ptr_idx: 0,
                    is_free_export: true,
                    closure_kind: CLOSURE_KIND_SHARED,
                    has_lends: false,
                    params: vec![StaticParamDesc {
                        name: "x".to_owned(),
                        is_kwarg: false,
                        ownership: PARAM_OWNERSHIP_LAST,
                        ty_idx: 0,
                    }],
                    ret_ty_idx: Some(0),
                    throws_ty_idx: Some(3),
                    ..StaticFuncDesc::default()
                },
                // 5: Mut (mut x: float) -> int (for verifying no int->float coercion on mut)
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "f_mut_float".to_owned(),
                    entry_fn_ptr_idx: 0,
                    is_free_export: true,
                    closure_kind: CLOSURE_KIND_MUT,
                    has_lends: false,
                    params: vec![StaticParamDesc {
                        name: "x".to_owned(),
                        is_kwarg: false,
                        ownership: PARAM_OWNERSHIP_MUT,
                        ty_idx: 1,
                    }],
                    ret_ty_idx: Some(0),
                    throws_ty_idx: Some(3),
                    ..StaticFuncDesc::default()
                },
                // 6: Generic closure raw fn (1 type param, 1 capture) for specialize_callable test
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "f_generic_clo".to_owned(),
                    entry_fn_ptr_idx: 0,
                    is_free_export: false,
                    type_arg_count: 1,
                    capture_count: 1,
                    closure_kind: CLOSURE_KIND_ONCE,
                    has_lends: false,
                    params: Vec::new(),
                    ret_ty_idx: Some(0),
                    throws_ty_idx: Some(3),
                    ..StaticFuncDesc::default()
                },
            ],
            globals: Vec::new(),
            strings: Vec::new(),
            well_known: StaticWellKnown::default(),
        };

        let meta_bytes = borsh::to_vec(&meta).unwrap();
        let fn_ptrs = [dummy_trampoline as *const u8];
        let mut iface_table = vec![None; meta.interfaces.len()];
        let mut type_table = vec![AbiPtr::null(); meta.types.len()];
        let mut func_table = vec![AbiPtr::null(); meta.functions.len()];

        let tables = StaticRuntimeTables {
            classes_ptr: AbiMutPtr::null(),
            class_count: 0,
            enums_ptr: AbiMutPtr::null(),
            enum_count: 0,
            variants_ptr: AbiMutPtr::null(),
            variant_count: 0,
            interfaces_ptr: AbiMutPtr::new(iface_table.as_mut_ptr()),
            interface_count: iface_table.len() as u64,
            types_ptr: AbiMutPtr::new(type_table.as_mut_ptr()),
            type_count: type_table.len() as u64,
            funcs_ptr: AbiMutPtr::new(func_table.as_mut_ptr()),
            func_count: func_table.len() as u64,
            strings_ptr: AbiMutPtr::null(),
            string_count: 0,
            export_type_patches_ptr: AbiPtr::null(),
            export_type_patch_count: 0,
            class_symbol_slots_ptr: AbiPtr::null(),
            enum_symbol_slots_ptr: AbiPtr::null(),
        };

        let prog = unsafe { materialize_static_metadata(&meta_bytes, &fn_ptrs, &tables) };
        let prog_ptr = Box::into_raw(Box::new(prog));
        unsafe { worker.runtime().set_static_program(prog_ptr.cast()) };
        TestEnv {
            worker,
            prog: prog_ptr,
        }
    }

    fn fn_val(env: &TestEnv, idx: usize) -> Value {
        let prog = unsafe { &*env.prog };
        unsafe { Value::object(TAG_OBJ_FUNCTION, prog.functions()[idx].cast::<Object>()) }
    }

    fn ty_ref(env: &TestEnv, idx: usize) -> RealizedTy<TypeHead> {
        let prog = unsafe { &*env.prog };
        unsafe { prog.types()[idx].as_ref().ty.clone() }
    }

    #[test]
    fn shared_mut_once_function_value_fits_ty() {
        let env = build_test_env();
        let f_shared = fn_val(&env, 0);
        let f_mut = fn_val(&env, 1);
        let f_once = fn_val(&env, 2);

        let any_fn = ty_ref(&env, 5);
        let shared_fn = ty_ref(&env, 6);
        let mut_fn = ty_ref(&env, 7);
        let once_fn = ty_ref(&env, 8);
        let shared_ret_int = ty_ref(&env, 9);

        assert!(value_fits_ty(&env.worker, f_shared, &any_fn));
        assert!(value_fits_ty(&env.worker, f_shared, &shared_fn));
        assert!(!value_fits_ty(&env.worker, f_shared, &mut_fn));
        assert!(!value_fits_ty(&env.worker, f_shared, &once_fn));
        assert!(value_fits_ty(&env.worker, f_shared, &shared_ret_int));

        assert!(value_fits_ty(&env.worker, f_mut, &any_fn));
        assert!(!value_fits_ty(&env.worker, f_mut, &shared_fn));
        assert!(value_fits_ty(&env.worker, f_mut, &mut_fn));
        assert!(!value_fits_ty(&env.worker, f_mut, &once_fn));
        assert!(!value_fits_ty(&env.worker, f_mut, &shared_ret_int));

        assert!(value_fits_ty(&env.worker, f_once, &any_fn));
        assert!(!value_fits_ty(&env.worker, f_once, &shared_fn));
        assert!(!value_fits_ty(&env.worker, f_once, &mut_fn));
        assert!(value_fits_ty(&env.worker, f_once, &once_fn));
    }

    fn empty_prepared() -> PreparedCallArgs {
        PreparedCallArgs {
            args: bex2_heap_types::AbiPtr::null(),
            arg_count: 0,
            type_args: bex2_heap_types::AbiPtr::null(),
            type_arg_count: 0,
        }
    }

    fn make_string_map(w: &mut OSWorker, entries: &[(&str, Value)]) -> Value {
        let str_ty = w.sentinels().string_type;
        let unk_ty = w.sentinels().unknown_type;
        let mark = w.root_mark();
        let m = w.alloc_map_val(entries.len().max(2), str_ty, unk_ty);
        let r_m = w.push_root(m);
        for &(k, v) in entries {
            let r_v = w.push_root(v);
            let kv = w.alloc_string_val(k);
            let (mv, vv) = (w.get_root(r_m), w.get_root(r_v));
            unsafe { map_set(w, mv, kv, vv) };
            w.pop_roots_to(r_v);
        }
        let res = w.get_root(r_m);
        w.pop_roots_to(mark);
        res
    }

    fn make_val_arr(w: &mut OSWorker, vals: &[Value]) -> Value {
        let unk_ty = w.sentinels().unknown_type;
        let mark = w.root_mark();
        let a = w.alloc_array_val(vals.len(), unk_ty);
        let r_a = w.push_root(a);
        for &v in vals {
            let r_v = w.push_root(v);
            let (av, vv) = (w.get_root(r_a), w.get_root(r_v));
            unsafe { array_push(w, av, vv) };
            w.pop_roots_to(r_v);
        }
        let res = w.get_root(r_a);
        w.pop_roots_to(mark);
        res
    }

    fn make_marks_arr(w: &mut OSWorker, marks: &[i64]) -> Value {
        let int_ty = w.sentinels().int_type;
        let mark = w.root_mark();
        let a = w.alloc_array_val(marks.len(), int_ty);
        let r_a = w.push_root(a);
        for &m in marks {
            let av = w.get_root(r_a);
            unsafe { array_push(w, av, Value::int(m)) };
        }
        let res = w.get_root(r_a);
        w.pop_roots_to(mark);
        res
    }

    fn call_dynamic_prep(
        w: &mut OSWorker,
        f: Value,
        args_map: Value,
        allow_coercion: u8,
        out: &mut PreparedCallArgs,
    ) -> *const u8 {
        let (fh, fp) = value_to_parts(f);
        let (mh, mp) = value_to_parts(args_map);
        let (nh, np) = value_to_parts(Value::NULL);
        unsafe {
            baml_rt_call_dynamic_prepare(&raw mut *w, fh, fp, mh, mp, allow_coercion, nh, np, out)
        }
    }

    fn call_pos_prep(
        w: &mut OSWorker,
        f: Value,
        args: &[Value],
        marks: &[i64],
        out: &mut PreparedCallArgs,
    ) -> *const u8 {
        let mark = w.root_mark();
        let args_arr = make_val_arr(w, args);
        let r_args = w.push_root(args_arr);
        let marks_arr = make_marks_arr(w, marks);
        let (fh, fp) = value_to_parts(f);
        let (ah, ap) = value_to_parts(w.get_root(r_args));
        let (mh, mp) = value_to_parts(marks_arr);
        w.pop_roots_to(mark);
        unsafe { baml_rt_call_dynamic_positional_prepare(&raw mut *w, fh, fp, ah, ap, mh, mp, out) }
    }

    #[test]
    fn call_dynamic_prepare_validation_coercion_mut_and_own_removal() {
        let mut env = build_test_env();
        let f_shared = fn_val(&env, 0);
        let f_mut = fn_val(&env, 1); // (mut a: int, b: int | string) -> string
        let f_once = fn_val(&env, 2); // (mut u: int | string) -> int
        let f_lends = fn_val(&env, 3);
        let f_last = fn_val(&env, 4);
        let f_mut_float = fn_val(&env, 5); // (mut x: float) -> int
        let mut out = empty_prepared();

        // 1. Rejects has_lends == true and Last parameter
        let empty_map = make_string_map(&mut env.worker, &[]);
        for f in [f_lends, f_last] {
            let entry = call_dynamic_prep(&mut env.worker, f, empty_map, 0, &mut out);
            assert!(entry.is_null());
            assert!(env.worker.has_exception());
            env.worker.clear_exception();
        }

        // 2. Rejects int->float when allow_coercion == 0
        let s_hello = env.worker.alloc_string_val("hello");
        let map_int = make_string_map(&mut env.worker, &[("x", Value::int(7)), ("y", s_hello)]);
        let entry = call_dynamic_prep(&mut env.worker, f_shared, map_int, 0, &mut out);
        assert!(entry.is_null());
        assert!(env.worker.has_exception());
        env.worker.clear_exception();

        // 3. Succeeds with int->float when allow_coercion == 1, AND removes `own` param `y` from map!
        let s_hello = env.worker.alloc_string_val("hello");
        let map_coerce = make_string_map(&mut env.worker, &[("x", Value::int(7)), ("y", s_hello)]);
        let r_map = env.worker.push_root(map_coerce);
        let map_live = env.worker.get_root(r_map);
        let entry = call_dynamic_prep(&mut env.worker, f_shared, map_live, 1, &mut out);
        assert!(!entry.is_null());
        assert!(!env.worker.has_exception());
        let prepared = unsafe { out.args() };
        assert_eq!(prepared.len(), 2);
        assert_eq!(prepared[0].as_float(), Some(7.0));
        // `x` (Look) remains in map; `y` (Own) was removed!
        let kx = env.worker.alloc_string_val("x");
        let r_kx = env.worker.push_root(kx);
        let ky = env.worker.alloc_string_val("y");
        let (mv, kxv) = (env.worker.get_root(r_map), env.worker.get_root(r_kx));
        assert!(unsafe { map_has(&mut env.worker, mv, kxv) });
        let mv = env.worker.get_root(r_map);
        assert!(!unsafe { map_has(&mut env.worker, mv, ky) });
        env.worker.pop_roots_to(r_map);

        // 4. Named Mut: rejects int->float coercion even when allow_coercion == 1
        let map_mut_int = make_string_map(&mut env.worker, &[("x", Value::int(7))]);
        let entry = call_dynamic_prep(&mut env.worker, f_mut_float, map_mut_int, 1, &mut out);
        assert!(entry.is_null());
        assert!(env.worker.has_exception());
        env.worker.clear_exception();

        // 5. Named Mut: rejects non-exact union type (`int` for `mut int | string`)
        let map_mut_union = make_string_map(&mut env.worker, &[("u", Value::int(42))]);
        let entry = call_dynamic_prep(&mut env.worker, f_once, map_mut_union, 1, &mut out);
        assert!(entry.is_null());
        assert!(env.worker.has_exception());
        env.worker.clear_exception();

        // 6. Named Mut: wraps plain `int` in `SlotRef(Cell)` for `mut a: int`
        let map_mut_ok = make_string_map(
            &mut env.worker,
            &[("a", Value::int(55)), ("b", Value::int(9))],
        );
        let entry = call_dynamic_prep(&mut env.worker, f_mut, map_mut_ok, 0, &mut out);
        assert!(!entry.is_null());
        assert!(!env.worker.has_exception());
        let prepared = unsafe { out.args() }.to_vec();
        assert_eq!(prepared.len(), 2);
        assert_eq!(
            unsafe { value_layout(prepared[0]) },
            Some(ObjectLayout::SlotRef)
        );
        let loaded = unsafe { crate::slot_ref::slot_ref_load(&mut env.worker, prepared[0]) };
        assert_eq!(loaded.as_int(), Some(55));
        assert_eq!(prepared[1].as_int(), Some(9));
    }

    #[test]
    fn call_dynamic_positional_prepare_marks_slot_ref_abi_and_exact_mut_types() {
        let mut env = build_test_env();
        let f_mut = fn_val(&env, 1); // (mut a: int, b: int | string) -> string
        let f_once = fn_val(&env, 2); // (mut u: int | string) -> int
        let f_lends = fn_val(&env, 3);
        let mut out = empty_prepared();

        // 1. Rejects has_lends
        let entry = call_pos_prep(&mut env.worker, f_lends, &[Value::int(1)], &[0], &mut out);
        assert!(entry.is_null());
        assert!(env.worker.has_exception());
        env.worker.clear_exception();

        // 2. Rejects Look mark (0) passed to Mut param
        let entry = call_pos_prep(
            &mut env.worker,
            f_mut,
            &[Value::int(5), Value::int(9)],
            &[0, 0],
            &mut out,
        );
        assert!(entry.is_null());
        assert!(env.worker.has_exception());
        env.worker.clear_exception();

        // 3. (Mut, Mut) via SlotRef and (Mut, Look) via SlotRef:
        //    - SlotRef for `mut a: int` stays SlotRef
        //    - SlotRef for `b: int | string` (Look) MUST be unwrapped to the loaded value!
        let sr_a = wrap_in_slot_ref(&mut env.worker, Value::int(42));
        let r_sra = env.worker.push_root(sr_a);
        let sr_b = wrap_in_slot_ref(&mut env.worker, Value::int(9));
        let sr_a_live = env.worker.get_root(r_sra);
        let entry = call_pos_prep(
            &mut env.worker,
            f_mut,
            &[sr_a_live, sr_b],
            &[1, 1],
            &mut out,
        );
        env.worker.pop_roots_to(r_sra);
        assert!(!entry.is_null());
        assert!(!env.worker.has_exception());
        let prepared = unsafe { out.args() }.to_vec();
        assert_eq!(prepared.len(), 2);
        assert_eq!(
            unsafe { value_layout(prepared[0]) },
            Some(ObjectLayout::SlotRef)
        );
        assert_eq!(
            unsafe { crate::slot_ref::slot_ref_load(&mut env.worker, prepared[0]) }.as_int(),
            Some(42)
        );
        // `(Mut, Look)` unwrapped!
        assert_eq!(prepared[1].as_int(), Some(9));

        // 4. (Own, Mut): plain value with Own mark (2) passed to `mut a: int` MUST be wrapped in SlotRef(Cell)!
        let entry = call_pos_prep(
            &mut env.worker,
            f_mut,
            &[Value::int(77), Value::int(3)],
            &[2, 2],
            &mut out,
        );
        assert!(!entry.is_null());
        assert!(!env.worker.has_exception());
        let prepared = unsafe { out.args() }.to_vec();
        assert_eq!(prepared.len(), 2);
        assert_eq!(
            unsafe { value_layout(prepared[0]) },
            Some(ObjectLayout::SlotRef)
        );
        assert_eq!(
            unsafe { crate::slot_ref::slot_ref_load(&mut env.worker, prepared[0]) }.as_int(),
            Some(77)
        );
        assert_eq!(prepared[1].as_int(), Some(3));

        // 5. Rejects non-exact type for Mut param: `int` passed to `mut int | string` on f_once
        let entry = call_pos_prep(&mut env.worker, f_once, &[Value::int(42)], &[1], &mut out);
        assert!(entry.is_null());
        assert!(env.worker.has_exception());
        env.worker.clear_exception();

        // 6. Rejects Last mark (3)
        let entry = call_pos_prep(&mut env.worker, f_once, &[Value::int(42)], &[3], &mut out);
        assert!(entry.is_null());
        assert!(env.worker.has_exception());
        env.worker.clear_exception();
    }

    #[test]
    fn specialize_callable_preserves_closure_drop_thunk_byte() {
        let mut env = build_test_env();
        let prog = unsafe { &*env.prog };
        let raw_fn = prog.functions()[6];
        let unknown_ty = env.worker.sentinels().unknown_type;
        let int_ty = env.worker.sentinels().int_type;
        let cell_val = env.worker.alloc_cell_val(Value::int(123));
        let cell_ptr = unsafe {
            ThinPtr::<bex2_heap_types::CellObject>::from_addr(NonNull::new_unchecked(
                value_as_raw_ptr(cell_val).cast(),
            ))
        };
        let entry = unsafe { raw_fn.as_ref().entry };
        let clo = unsafe {
            env.worker.alloc_closure_with_entry(
                CalleeLayout::EMPTY.with_drop_thunk(),
                entry,
                raw_fn,
                &[unknown_ty],
                &[cell_ptr],
            )
        };
        let clo_val = unsafe { Value::object(TAG_OBJ_FUNCTION, clo.cast::<Object>()) };
        let int_ty_val = unsafe { Value::object(bex2_abi::TAG_OBJ_TYPE, int_ty.cast::<Object>()) };
        let (ch, cp) = value_to_parts(clo_val);
        let mut specialized = Value::NULL;
        unsafe {
            baml_rt_specialize_callable(
                &raw mut *env.worker,
                ch,
                cp,
                &raw const int_ty_val,
                1,
                &raw mut specialized,
            );
        }
        assert!(!env.worker.has_exception());
        assert_eq!(
            unsafe { value_layout(specialized) },
            Some(ObjectLayout::Closure)
        );
        let spec_clo = unsafe {
            ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(
                value_as_raw_ptr(specialized).cast(),
            ))
            .as_ref()
        };
        assert_eq!(spec_clo.layout().bound_tas(), Some(1));
        assert!(
            spec_clo.layout().has_drop_thunk(),
            "specializing a closure must preserve its drop-thunk flag in CalleeLayout"
        );
    }

    #[test]
    fn call_dynamic_positional_prepare_updates_marks_for_ownership_transfer() {
        let mut env = build_test_env();
        let f_shared = fn_val(&env, 0); // (x: float, own y: string) -> int
        let f_mut = fn_val(&env, 1); // (mut a: int, b: int | string) -> string
        let mut out = empty_prepared();

        // 1. (Own, Look) + (Own, Own): mark 0 stays 2 (caller drops), mark 1 becomes -1 (callee owns).
        let s_hi = env.worker.alloc_string_val("hi");
        let args = make_val_arr(&mut env.worker, &[Value::float(1.5), s_hi]);
        let r_args = env.worker.push_root(args);
        let marks = make_marks_arr(&mut env.worker, &[2, 2]);
        let r_marks = env.worker.push_root(marks);
        let (fh, fp) = value_to_parts(f_shared);
        let (ah, ap) = value_to_parts(env.worker.get_root(r_args));
        let (mh, mp) = value_to_parts(env.worker.get_root(r_marks));
        let entry = unsafe {
            baml_rt_call_dynamic_positional_prepare(
                &raw mut *env.worker,
                fh,
                fp,
                ah,
                ap,
                mh,
                mp,
                &raw mut out,
            )
        };
        assert!(!entry.is_null());
        assert!(!env.worker.has_exception());
        let marks_live = env.worker.get_root(r_marks);
        let marks_obj = value_as_raw_ptr(marks_live).cast::<ArrayObject>();
        let (_, m_st) = unsafe { snapshot_array_len_and_storage(marks_obj) };
        let m_data = unsafe { array_storage_data_ptr(m_st.addr().as_ptr().cast::<u8>()) };
        assert_eq!(unsafe { (*m_data).get_relaxed() }.as_int(), Some(2));
        assert_eq!(unsafe { (*m_data.add(1)).get_relaxed() }.as_int(), Some(-1));
        env.worker.pop_roots_to(r_args);

        // 2. (Own, Mut) + (Own, Look): mark 0 becomes -2 and args[0] holds SlotRef; mark 1 stays 2.
        let args = make_val_arr(&mut env.worker, &[Value::int(77), Value::int(3)]);
        let r_args = env.worker.push_root(args);
        let marks = make_marks_arr(&mut env.worker, &[2, 2]);
        let r_marks = env.worker.push_root(marks);
        let (fh, fp) = value_to_parts(f_mut);
        let (ah, ap) = value_to_parts(env.worker.get_root(r_args));
        let (mh, mp) = value_to_parts(env.worker.get_root(r_marks));
        let entry = unsafe {
            baml_rt_call_dynamic_positional_prepare(
                &raw mut *env.worker,
                fh,
                fp,
                ah,
                ap,
                mh,
                mp,
                &raw mut out,
            )
        };
        assert!(!entry.is_null());
        assert!(!env.worker.has_exception());
        let marks_live = env.worker.get_root(r_marks);
        let marks_obj = value_as_raw_ptr(marks_live).cast::<ArrayObject>();
        let (_, m_st) = unsafe { snapshot_array_len_and_storage(marks_obj) };
        let m_data = unsafe { array_storage_data_ptr(m_st.addr().as_ptr().cast::<u8>()) };
        assert_eq!(unsafe { (*m_data).get_relaxed() }.as_int(), Some(-2));
        assert_eq!(unsafe { (*m_data.add(1)).get_relaxed() }.as_int(), Some(2));
        let args_live = env.worker.get_root(r_args);
        let args_obj = value_as_raw_ptr(args_live).cast::<ArrayObject>();
        let (_, a_st) = unsafe { snapshot_array_len_and_storage(args_obj) };
        let a_data = unsafe { array_storage_data_ptr(a_st.addr().as_ptr().cast::<u8>()) };
        let stored_sr = unsafe { (*a_data).get_relaxed() };
        assert_eq!(
            unsafe { value_layout(stored_sr) },
            Some(ObjectLayout::SlotRef)
        );
        env.worker.pop_roots_to(r_args);

        // 3. Validation failure (wrong type for arg 1): marks_arr MUST stay untouched!
        let args = make_val_arr(&mut env.worker, &[Value::float(1.5), Value::int(999)]);
        let r_args = env.worker.push_root(args);
        let marks = make_marks_arr(&mut env.worker, &[2, 2]);
        let r_marks = env.worker.push_root(marks);
        let (fh, fp) = value_to_parts(f_shared);
        let (ah, ap) = value_to_parts(env.worker.get_root(r_args));
        let (mh, mp) = value_to_parts(env.worker.get_root(r_marks));
        let entry = unsafe {
            baml_rt_call_dynamic_positional_prepare(
                &raw mut *env.worker,
                fh,
                fp,
                ah,
                ap,
                mh,
                mp,
                &raw mut out,
            )
        };
        assert!(entry.is_null());
        assert!(env.worker.has_exception());
        env.worker.clear_exception();
        let marks_live = env.worker.get_root(r_marks);
        let marks_obj = value_as_raw_ptr(marks_live).cast::<ArrayObject>();
        let (_, m_st) = unsafe { snapshot_array_len_and_storage(marks_obj) };
        let m_data = unsafe { array_storage_data_ptr(m_st.addr().as_ptr().cast::<u8>()) };
        assert_eq!(unsafe { (*m_data).get_relaxed() }.as_int(), Some(2));
        assert_eq!(unsafe { (*m_data.add(1)).get_relaxed() }.as_int(), Some(2));
        env.worker.pop_roots_to(r_args);
    }
}

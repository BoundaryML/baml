//! Native implementations for `reflect.signature` and the scheduler-safe 3-step
//! `reflect.call_any` prepare/check helpers (`baml_std/reflect/reflect.baml`),
//! plus `baml_rt_alloc_realized_func` for first-class specialized generic functions.

use std::ptr::NonNull;

use baml_type::{CallLayout, FunctionParamMode, Name, RealizedFunctionParamTy, RealizedTy};
use bex2_abi::{
    OSWorker, PreparedCallArgs, TAG_OBJ_FUNCTION, value_as_raw_ptr, value_from_parts, value_layout,
};
use bex2_heap_types::{
    BoundMethodObject, CalleeLayout, ClosureObject, FunctionIdentity, HostClosureObject, Object,
    ObjectLayout, RawFunctionObject, RealizedFunctionObject, ThinPtr, TypeHead, TypeObject, Value,
};

const CALLEE_LAYOUT_BOUND_TAS_TAG: u8 = 1;

#[inline]
const fn callee_layout_with_bound_tas(bound: usize) -> CalleeLayout {
    #[allow(clippy::cast_possible_truncation)]
    let [lo, hi] = (if bound > u16::MAX as usize {
        u16::MAX
    } else {
        bound as u16
    })
    .to_le_bytes();
    CalleeLayout::new([lo, hi, CALLEE_LAYOUT_BOUND_TAS_TAG, 0, 0, 0])
}

#[inline]
const fn bound_tas_from_layout(layout: CalleeLayout) -> Option<usize> {
    let raw = layout.raw();
    if raw[2] == CALLEE_LAYOUT_BOUND_TAS_TAG {
        Some(u16::from_le_bytes([raw[0], raw[1]]) as usize)
    } else {
        None
    }
}

unsafe fn alloc_realized_fn_val(
    w: &mut OSWorker,
    entry: bex2_heap_types::EntryPoint,
    raw_fn: ThinPtr<RawFunctionObject>,
    ta_ptrs: &[ThinPtr<TypeObject>],
    bound_len: usize,
) -> Value {
    let rf = unsafe {
        w.alloc_realized_function_with_entry(
            callee_layout_with_bound_tas(bound_len),
            entry,
            raw_fn,
            ta_ptrs,
        )
    };
    unsafe { Value::object(TAG_OBJ_FUNCTION, rf.cast::<Object>()) }
}

unsafe fn alloc_bound_method_val(
    w: &mut OSWorker,
    entry: bex2_heap_types::EntryPoint,
    raw_fn: ThinPtr<RawFunctionObject>,
    recv: Value,
    ta_ptrs: &[ThinPtr<TypeObject>],
    bound_len: usize,
) -> Value {
    let bm = unsafe {
        w.alloc_bound_method_with_entry(
            callee_layout_with_bound_tas(bound_len),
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

/// Fills the worker's `call_args` with `args` followed by already-boxed
/// `TypeObject` `Value`s in `type_args`.
///
/// Same validity contract as [`write_call_args`].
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
use crate::ops::{array_push, map_set};

// ============================================================================
// Reconstructed callable metadata
// ============================================================================

struct ReconstructedCallable {
    name: Option<String>,
    docstring: Option<String>,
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
        | FunctionIdentity::ImplMethod { name, .. } => Some((**name).to_owned()),
        FunctionIdentity::Lambda { .. }
        | FunctionIdentity::TaggedTemplateBody { .. }
        | FunctionIdentity::Init
        | FunctionIdentity::InitLet(_)
        | FunctionIdentity::InitText => None,
    }
}

pub(crate) fn telemetry_callable_name(value: Value) -> Option<String> {
    let layout = unsafe { value_layout(value) }?;
    let raw = NonNull::new(value_as_raw_ptr(value))?;
    let function = unsafe {
        match layout {
            ObjectLayout::RawFunction => ThinPtr::<RawFunctionObject>::from_addr(raw.cast()),
            ObjectLayout::Closure => *ThinPtr::<ClosureObject>::from_addr(raw.cast())
                .as_ref()
                .function(),
            ObjectLayout::BoundMethod => *ThinPtr::<BoundMethodObject>::from_addr(raw.cast())
                .as_ref()
                .function(),
            ObjectLayout::RealizedFunction => {
                *ThinPtr::<RealizedFunctionObject>::from_addr(raw.cast())
                    .as_ref()
                    .function()
            }
            _ => return None,
        }
    };
    let function = unsafe { function.as_ref() };
    let name = declared_fn_name(&function);
    Some(name.unwrap_or_else(|| "<lambda>".to_owned()))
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
            let bound_count = bound_tas_from_layout(*rf_ref.layout())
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
            let bound_count = bound_tas_from_layout(*bm_ref.layout())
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
                })
                .collect();
            let ret = unsafe { hc_ref.return_ty().as_ref().ty.clone() };
            let throws = unsafe { hc_ref.throws_ty().as_ref().ty.clone() };
            Ok(ReconstructedCallable {
                name: None,
                docstring: None,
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
        throw_user_panic(
            w,
            &format!("reflect.call_any: invalid argument `{argument}`"),
        );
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

// ============================================================================
// `reflect.signature(f: AnyFunction) -> reflect.Signature throws never`
// ============================================================================

/// `reflect.signature(f: reflect.AnyFunction) -> reflect.Signature throws never`
#[unsafe(export_name = "__baml_rust_F_7_reflect_0_9_signature")]
pub unsafe extern "C" fn reflect_signature(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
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
    ];
    let sig_inst = alloc_instance_with_fields(w, sig_cls, &[], &sig_fields);
    w.pop_roots_to(mark);

    if !out.is_null() {
        unsafe { *out = sig_inst };
    }
}

// ============================================================================
// Scheduler-safe 3-step `reflect.call_any` runtime helpers
// ============================================================================

/// Step 1 of `reflect.call_any`: validates `f` and `args_map`, writes the ordered
/// positional arguments (including any closure/bound-method prefix arg) and any bound
/// type arguments into `*out`, and returns the trampoline entry pointer for Cranelift's
/// direct `call_indirect` (or null, with `*out` untouched, when it throws).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_call_any_prepare(
    worker: *mut OSWorker,
    f_hdr: u64,
    f_pay: u64,
    args_hdr: u64,
    args_pay: u64,
    out: *mut PreparedCallArgs,
) -> *const u8 {
    let w = unsafe { &mut *worker };
    let f_val = value_from_parts(f_hdr, f_pay);
    let args_val = value_from_parts(args_hdr, args_pay);

    let info = match extract_callable(w, f_val) {
        Ok(i) => i,
        Err(CallableExtractError::UnspecializedGeneric(name)) => {
            throw_compilation_error(
                w,
                "E0165",
                &format!(
                    "generic function `{name}` cannot be invoked through reflection: its body needs type arguments"
                ),
            );
            return std::ptr::null();
        }
        Err(CallableExtractError::NotCallable) => {
            throw_user_panic(w, "reflect.call_any expects a function value");
            return std::ptr::null();
        }
    };

    let mark = w.root_mark();
    let r_prefix = info.prefix_arg.map(|v| w.push_root(v));
    let r_bound_tas: Vec<usize> = info
        .bound_type_args
        .iter()
        .map(|&tptr| {
            let tv = unsafe { Value::object(bex2_abi::TAG_OBJ_TYPE, tptr.cast::<Object>()) };
            w.push_root(tv)
        })
        .collect();
    let Some(provided) = read_string_map_entries(w, args_val) else {
        w.pop_roots_to(mark);
        throw_user_panic(
            w,
            "reflect.call_any expects a map<string, unknown> argument",
        );
        return std::ptr::null();
    };
    let mut info = info;
    if let Some(rp) = r_prefix {
        info.prefix_arg = Some(w.get_root(rp));
    }
    for (slot, &rt) in info.bound_type_args.iter_mut().zip(&r_bound_tas) {
        let raw = bex2_abi::value_as_raw_ptr(w.get_root(rt));
        *slot = unsafe { ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    }
    let mut final_args: Vec<Value> = Vec::with_capacity(info.params.len() + 1);
    if let Some(prefix) = info.prefix_arg {
        final_args.push(prefix);
    }

    let mut addressable: Vec<String> = Vec::with_capacity(info.params.len());
    let mut matched = 0usize;
    let mut positional_idx = 0usize;

    for param in &info.params {
        let key = match (&param.name, param.mode) {
            (Some(name), _) => Some(name.as_str().to_owned()),
            (None, FunctionParamMode::Required) => Some(format!("$arg{positional_idx}")),
            (None, FunctionParamMode::Optional) => None,
        };
        if param.mode == FunctionParamMode::Required {
            positional_idx += 1;
        }
        let provided_val = key
            .as_deref()
            .and_then(|k| provided.iter().find(|(pk, _)| pk == k).map(|(_, v)| *v));
        if let Some(k) = &key {
            addressable.push(k.clone());
        }
        match (param.mode, provided_val) {
            (_, Some(v)) => {
                let Some(prepared) = prepare_call_any_argument(w, v, &param.ty) else {
                    let got = value_concrete_ty(w, v).unwrap_or(RealizedTy::Unknown);
                    w.pop_roots_to(mark);
                    throw_invalid_argument_error(
                        w,
                        key.as_deref().unwrap_or(""),
                        param.ty.clone(),
                        got,
                    );
                    return std::ptr::null();
                };
                matched += 1;
                final_args.push(prepared);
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
                final_args.push(Value::OMITTED);
            }
        }
    }

    if matched != provided.len() {
        let (unknown_key, unknown_val) = provided
            .iter()
            .find(|(k, _)| !addressable.iter().any(|a| a == k))
            .map_or((String::new(), Value::NULL), |(k, v)| (k.clone(), *v));
        let got = value_concrete_ty(w, unknown_val).unwrap_or(RealizedTy::Unknown);
        let expected = RealizedTy::Function {
            params: info.params,
            ret: Box::new(info.ret),
            throws: Box::new(info.throws),
        };
        w.pop_roots_to(mark);
        throw_invalid_argument_error(w, &unknown_key, expected, got);
        return std::ptr::null();
    }

    w.pop_roots_to(mark);
    let prepared = write_call_args(w, &final_args, &info.bound_type_args);
    unsafe { out.write(prepared) };
    info.entry
}

/// Step 3 of `reflect.call_any`: verifies the callee's return value fits the
/// promised return type `R` (no-op when `R` is `unknown`).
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
        throw_invalid_argument_error(w, "reflect.call_any return value", expected_ty, got);
    }
}

/// Allocates a [`RealizedFunctionObject`] specializing `raw_fn_ptr` with
/// `ta_ptr[0..nta]` (powers `Rvalue::MakeGenericFunction` / `Constant::GenericFunction`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_realized_func(
    worker: *mut OSWorker,
    raw_fn_ptr: *const RawFunctionObject,
    ta_ptr: *const Value,
    nta: usize,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some(raw_nn) = NonNull::new(raw_fn_ptr.cast_mut().cast::<()>()) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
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
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Decodes a compact `CallLayout` byte blob (`baml_cranelift::reach::encode_call_layout`).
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

/// Prepares an indirect `Terminator::CallValue` with a non-trivial `CallLayout`
/// for scheduler-safe `call_indirect` dispatch. Same `out` and return contract as
/// [`baml_rt_call_any_prepare`].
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

    // Realize `frame` type args into GC `TypeObject` `Value`s. Root all input
    // `args` and `method_ta_slice` across any GC allocations so moving GC
    // updates every pointer before copying them into `worker.ext.call_args`.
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

/// Resolves `Rvalue::MakeVirtualFunction`: looks up the implementation of
/// `iface<iface_args>::method_idx` for `self_ty` and returns a `RawFunctionObject`
/// or `RealizedFunctionObject` carrying the impl frame + `method_ta`.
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
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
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
        if !out.is_null() {
            unsafe { *out = val };
        }
        return;
    }

    // Allocate & root each `TypeObject` in `frame` so GC cannot invalidate earlier ones.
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
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Extracts the receiver's class/container type arguments (matching
/// `bex_vm::BexVm::receiver_type_args`).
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

/// Allocates a [`BoundMethodObject`] carrying receiver-curried or explicit type
/// arguments (`Rvalue::MakeBoundMethod` with `BoundFrame::Receiver` when
/// `type_arity > 0` or `BoundFrame::Explicit`).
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
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some(raw_nn) = NonNull::new(raw_fn_ptr.cast_mut().cast::<()>()) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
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
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Resolves `Rvalue::MakeVirtualBoundMethod`: looks up `iface<iface_args>::method_idx`
/// for `receiver`'s concrete runtime type and returns a [`BoundMethodObject`] carrying
/// `receiver` and `[impl_frame..., method_ta...]`.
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
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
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
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// `Rvalue::MakeGenericFunctionFromValue`: specializes a runtime callable value
/// (`RawFunction`, `BoundMethod`, or `Closure`) with `ta_ptr[0..nta]`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_specialize_callable(
    worker: *mut OSWorker,
    val_hdr: u64,
    val_pay: u64,
    ta_ptr: *const Value,
    nta: usize,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let val = value_from_parts(val_hdr, val_pay);
    if nta == 0 || ta_ptr.is_null() {
        if !out.is_null() {
            unsafe { *out = val };
        }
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
        let prefix_len = bound_tas_from_layout(callee_layout)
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
                    callee_layout_with_bound_tas(bound_len),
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
    if !out.is_null() {
        unsafe { *out = result };
    }
}

//! Native implementations for `reflect.Package.*` and `reflect._render_cause`
//! (`baml_std/reflect/reflect.baml`).

use std::{ffi::c_void, ptr::NonNull};

use baml_type::{RealizedTy, normalize::TypeContext, type_kind::TypeKind};
use bex2_abi::{
    OSWorker, TAG_OBJ_FUNCTION, TAG_OBJ_GENERIC, instance_slots_ptr, value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    LocalName, MapEntry, Object, ObjectLayout, PackageObject, RawFunctionObject, ThinPtr, TypeHead,
    TypeObject, Value,
};

use super::{
    alloc_instance_with_fields, alloc_kind_view, alloc_type_val, arg_at, callable_realized_ty,
    program_of, read_string_arg, read_type_ty, throw_compilation_error, throw_user_panic,
    type_context::RuntimeTypeContext, value_concrete_ty, value_fits_ty,
};
use crate::ops::{format_value_to_string, map_set};

// ============================================================================
// Package helpers
// ============================================================================

fn format_local_name(local: &LocalName) -> String {
    let ns: &str = &local.namespace;
    let name: &str = &local.name;
    if ns.is_empty() {
        format!("root.{name}")
    } else {
        format!("root.{ns}.{name}")
    }
}

fn parse_local_name(s: &str) -> (&str, &str) {
    let s = s.strip_prefix("root.").unwrap_or(s);
    match s.rsplit_once('.') {
        Some((ns, name)) => (ns, name),
        None => ("", s),
    }
}

fn matches_local(local: &LocalName, ns: &str, name: &str) -> bool {
    &*local.namespace == ns && &*local.name == name
}

/// The functions of `pkg` that a user can see.
fn listed_functions(
    pkg: &PackageObject,
) -> impl Iterator<Item = &MapEntry<LocalName, ThinPtr<RawFunctionObject>>> {
    unsafe { pkg.free_functions.as_slice_unchecked() }
        .iter()
        .filter(|entry| !unsafe { entry.value.as_ref() }.is_macro)
}

pub(crate) fn alloc_package_val(w: &mut OSWorker, pkg_ptr: ThinPtr<PackageObject>) -> Value {
    let pkg_cls = program_of(w)
        .and_then(|p| p.find_reflect_class("", "Package"))
        .expect("reflect.Package class missing from static metadata");
    let inner = unsafe { Value::object(TAG_OBJ_GENERIC, pkg_ptr.cast::<Object>()) };
    alloc_instance_with_fields(w, pkg_cls, &[], &[inner])
}

pub(crate) fn read_package_ptr(
    w: &mut OSWorker,
    self_val: Value,
) -> Option<ThinPtr<PackageObject>> {
    if unsafe { value_layout(self_val) } != Some(ObjectLayout::Instance) {
        throw_user_panic(w, "reflect.Package receiver is not a Package instance");
        return None;
    }
    let raw = value_as_raw_ptr(self_val);
    let inst = unsafe {
        ThinPtr::<bex2_heap_types::InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
    };
    let inst_ref = unsafe { inst.as_ref() };
    let ta_count = usize::from(*inst_ref.type_args());
    let field_count = usize::from(*inst_ref.fields());
    if field_count == 0 {
        throw_user_panic(w, "reflect.Package instance has no `_inner` field");
        return None;
    }
    let slots = unsafe { instance_slots_ptr(raw) };
    let inner = unsafe { (*slots.add(ta_count)).get_relaxed() };
    if unsafe { value_layout(inner) } != Some(ObjectLayout::Package) {
        throw_user_panic(w, "reflect.Package `_inner` does not hold a PackageObject");
        return None;
    }
    let pkg_raw = value_as_raw_ptr(inner);
    Some(unsafe { ThinPtr::<PackageObject>::from_addr(NonNull::new_unchecked(pkg_raw.cast())) })
}

fn read_global_slot(w: &OSWorker, slot: u32) -> Value {
    let base = w.ext.globals_ptr;
    if base.is_null() {
        return Value::NULL;
    }
    let atomic_slot = unsafe {
        &*base
            .cast::<bex2_heap_types::SharedValue>()
            .add(slot as usize)
    };
    atomic_slot.get_relaxed()
}

fn throw_not_found(w: &mut OSWorker, message: &str) {
    let mark = w.root_mark();
    let msg_v = w.alloc_string_val(message);
    let r_msg = w.push_root(msg_v);
    if let Some(cls) = program_of(w).and_then(|p| p.find_reflect_class("errors", "NotFound")) {
        let msg = w.get_root(r_msg);
        let inst = alloc_instance_with_fields(w, cls, &[], &[msg]);
        w.pop_roots_to(mark);
        w.raise_exception(inst);
    } else {
        w.pop_roots_to(mark);
        w.throw_panic(bex2_abi::RtPanic::UserPanic(message));
    }
}

fn throw_type_mismatch(w: &mut OSWorker, message: &str) {
    let mark = w.root_mark();
    let msg_v = w.alloc_string_val(message);
    let r_msg = w.push_root(msg_v);
    if let Some(cls) = program_of(w).and_then(|p| p.find_reflect_class("errors", "TypeMismatch")) {
        let msg = w.get_root(r_msg);
        let inst = alloc_instance_with_fields(w, cls, &[], &[msg]);
        w.pop_roots_to(mark);
        w.raise_exception(inst);
    } else {
        w.pop_roots_to(mark);
        w.throw_panic(bex2_abi::RtPanic::UserPanic(message));
    }
}

fn reflect_class_type_obj(w: &mut OSWorker, ns: &str, name: &str) -> Option<ThinPtr<TypeObject>> {
    let cls = program_of(w)?.find_reflect_class(ns, name)?;
    let cls_ref = unsafe { cls.as_ref() };
    let head = unsafe { TypeHead::new(*cls_ref.type_tag(), cls.cast::<Object>()) };
    Some(w.alloc_type(None, RealizedTy::Class(head, Box::new([]))))
}

fn reflect_class_union_type_obj(
    w: &mut OSWorker,
    first: &str,
    second: &str,
) -> Option<ThinPtr<TypeObject>> {
    let p = program_of(w)?;
    let c1 = p.find_reflect_class("", first)?;
    let c2 = p.find_reflect_class("", second)?;
    let h1 = unsafe { TypeHead::new(*c1.as_ref().type_tag(), c1.cast::<Object>()) };
    let h2 = unsafe { TypeHead::new(*c2.as_ref().type_tag(), c2.cast::<Object>()) };
    Some(w.alloc_type(
        None,
        RealizedTy::Union(Box::new([
            RealizedTy::Class(h1, Box::new([])),
            RealizedTy::Class(h2, Box::new([])),
        ])),
    ))
}

// ============================================================================
// C-ABI: `Rvalue::PackageConst`
// ============================================================================

/// Allocates a `reflect.Package` wrapper for static or grafted package `pkg_idx`
/// (powers `reflect.Package.current()` via `Rvalue::PackageConst`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_current_package(
    worker: *mut OSWorker,
    pkg_idx: usize,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some(pkg_ptr) = program_of(w).and_then(|p| {
        u32::try_from(pkg_idx)
            .ok()
            .and_then(|id| p.package_by_runtime_id(id))
    }) else {
        throw_user_panic(
            w,
            &format!("reflect.Package.current(): package index {pkg_idx} out of bounds"),
        );
        return;
    };
    let val = alloc_package_val(w, pkg_ptr);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

// ============================================================================
// `reflect.Package.*` BEP-092 native methods
// ============================================================================

/// `reflect.Package.root() -> reflect.Package throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_4_root")]
pub unsafe extern "C" fn reflect_package_root(
    worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some(pkg_ptr) =
        program_of(w).and_then(super::super::static_materialize::MaterializedProgram::root_package)
    else {
        throw_user_panic(w, "reflect.Package.root(): static program not initialized");
        return;
    };
    let val = alloc_package_val(w, pkg_ptr);
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// `reflect.Package.find_class(self, name: string) -> reflect.Class? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_11_find_uclass")]
pub unsafe extern "C" fn reflect_package_find_class(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let name_val = unsafe { arg_at(argv, 1) };
    let Some(pkg_ptr) = read_package_ptr(w, self_val) else {
        return;
    };
    let Some(name_str) = read_string_arg(name_val) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let (ns, bare) = parse_local_name(&name_str);
    let pkg = unsafe { pkg_ptr.as_ref() };
    let classes = unsafe { pkg.classes.as_slice_unchecked() };
    let found = classes
        .iter()
        .find(|MapEntry { key: local, .. }| matches_local(local, ns, bare))
        .map(|MapEntry { value: cls_ptr, .. }| *cls_ptr);

    let res = if let Some(cls_ptr) = found {
        let cls_ref = unsafe { cls_ptr.as_ref() };
        let kind = if *cls_ref.type_args() > 0 {
            TypeKind::GenericClass
        } else {
            TypeKind::Class
        };
        let head = unsafe { TypeHead::new(*cls_ref.type_tag(), cls_ptr.cast::<Object>()) };
        let mark = w.root_mark();
        let tv = alloc_type_val(w, RealizedTy::Class(head, Box::new([])));
        let r_tv = w.push_root(tv);
        let view = alloc_kind_view(w, kind, w.get_root(r_tv));
        w.pop_roots_to(mark);
        view
    } else {
        Value::NULL
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Package.find_enum(self, name: string) -> reflect.Enum? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_10_find_uenum")]
pub unsafe extern "C" fn reflect_package_find_enum(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let name_val = unsafe { arg_at(argv, 1) };
    let Some(pkg_ptr) = read_package_ptr(w, self_val) else {
        return;
    };
    let Some(name_str) = read_string_arg(name_val) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let (ns, bare) = parse_local_name(&name_str);
    let pkg = unsafe { pkg_ptr.as_ref() };
    let enums = unsafe { pkg.enums.as_slice_unchecked() };
    let found = enums
        .iter()
        .find(|MapEntry { key: local, .. }| matches_local(local, ns, bare))
        .map(|MapEntry { value: en_ptr, .. }| *en_ptr);

    let res = if let Some(en_ptr) = found {
        let en_ref = unsafe { en_ptr.as_ref() };
        let head = unsafe { TypeHead::new(*en_ref.type_tag(), en_ptr.cast::<Object>()) };
        let mark = w.root_mark();
        let tv = alloc_type_val(w, RealizedTy::Enum(head));
        let r_tv = w.push_root(tv);
        let view = alloc_kind_view(w, TypeKind::Enum, w.get_root(r_tv));
        w.pop_roots_to(mark);
        view
    } else {
        Value::NULL
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Package.find_interface(self, name: string) -> reflect.Interface? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_15_find_uinterface")]
pub unsafe extern "C" fn reflect_package_find_interface(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let name_val = unsafe { arg_at(argv, 1) };
    let Some(pkg_ptr) = read_package_ptr(w, self_val) else {
        return;
    };
    let Some(name_str) = read_string_arg(name_val) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let (ns, bare) = parse_local_name(&name_str);
    let pkg = unsafe { pkg_ptr.as_ref() };
    let ifaces = unsafe { pkg.interfaces.as_slice_unchecked() };
    let found = ifaces
        .iter()
        .find(|MapEntry { key: local, .. }| matches_local(local, ns, bare))
        .map(|MapEntry { value: if_ptr, .. }| *if_ptr);

    let res = if let Some(if_ptr) = found {
        let if_ref = unsafe { if_ptr.as_ref() };
        let kind = if *if_ref.type_args() > 0 || *if_ref.associated_types() > 0 {
            TypeKind::GenericInterface
        } else {
            TypeKind::Interface
        };
        let head = unsafe { TypeHead::new(*if_ref.type_tag(), if_ptr.cast::<Object>()) };
        let mark = w.root_mark();
        let tv = alloc_type_val(w, RealizedTy::Interface(head, Box::new([]), Box::new([])));
        let r_tv = w.push_root(tv);
        let view = alloc_kind_view(w, kind, w.get_root(r_tv));
        w.pop_roots_to(mark);
        view
    } else {
        Value::NULL
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Package.find_function<F>(self, name: string) -> F? throws reflect.errors.CompilationError`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_14_find_ufunction")]
pub unsafe extern "C" fn reflect_package_find_function(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let name_val = unsafe { arg_at(argv, 1) };
    let expected_val = unsafe { arg_at(argv, 2) }; // type arg `F`

    let Some(pkg_ptr) = read_package_ptr(w, self_val) else {
        return;
    };
    let Some(name_str) = read_string_arg(name_val) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let (ns, bare) = parse_local_name(&name_str);
    let pkg = unsafe { pkg_ptr.as_ref() };
    let Some(MapEntry { value: fn_ptr, .. }) =
        listed_functions(&pkg).find(|MapEntry { key: local, .. }| matches_local(local, ns, bare))
    else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };

    let func_ref = unsafe { fn_ptr.as_ref() };
    let fn_val = unsafe { Value::object(TAG_OBJ_FUNCTION, fn_ptr.cast::<Object>()) };

    let Some(actual_ty) = callable_realized_ty(w, fn_val) else {
        if !func_ref.type_args.is_empty() {
            let full = format_local_name(&bex2_heap_types::LocalName {
                namespace: ns.into(),
                name: bare.into(),
            });
            throw_compilation_error(
                w,
                "E0165",
                &format!(
                    "generic function `{full}` cannot be extracted through reflection: its signature still mentions its own type parameters"
                ),
            );
            return;
        }
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };

    if func_ref.body_required_type_args > 0 {
        throw_compilation_error(
            w,
            "E0165",
            &format!(
                "generic function `{bare}` cannot be invoked through reflection: its body needs type arguments"
            ),
        );
        return;
    }

    let Some(expected_ty) = read_type_ty(expected_val) else {
        throw_compilation_error(
            w,
            "E0001",
            "reflect.Package.find_function: missing expected contract type `F`",
        );
        return;
    };

    let ctx = RuntimeTypeContext::from_worker(w);
    if !ctx.is_subtype(actual_ty.as_ty(), expected_ty.as_ty()) {
        throw_compilation_error(
            w,
            "E0001",
            &format!(
                "function `{name_str}` has type `{actual_ty}`, which is not a subtype of requested contract `{expected_ty}`"
            ),
        );
        return;
    }

    if !out.is_null() {
        unsafe { *out = fn_val };
    }
}

/// `reflect.Package.classes(self) -> map<string, reflect.Class> throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_7_classes")]
pub unsafe extern "C" fn reflect_package_classes(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some(pkg_ptr) = read_package_ptr(w, self_val) else {
        return;
    };
    let pkg = unsafe { pkg_ptr.as_ref() };
    let mut entries: Vec<(String, TypeHead, TypeKind)> =
        unsafe { pkg.classes.as_slice_unchecked() }
            .iter()
            .map(
                |MapEntry {
                     key: local,
                     value: cls_ptr,
                 }| {
                    let cls_ref = unsafe { cls_ptr.as_ref() };
                    let kind = if *cls_ref.type_args() > 0 {
                        TypeKind::GenericClass
                    } else {
                        TypeKind::Class
                    };
                    let head =
                        unsafe { TypeHead::new(*cls_ref.type_tag(), cls_ptr.cast::<Object>()) };
                    (format_local_name(local), head, kind)
                },
            )
            .collect();
    entries.sort_by_key(|(_, head, _)| head.type_tag().raw());

    let mark = w.root_mark();
    let val_ty = reflect_class_union_type_obj(w, "Class", "GenericClass")
        .unwrap_or_else(|| w.sentinels().unknown_type);
    let str_ty = w.sentinels().string_type;
    let map_val = w.alloc_map_val(entries.len(), str_ty, val_ty);
    let r_map = w.push_root(map_val);
    for (k, head, kind) in entries {
        let iter_mark = w.root_mark();
        let kv = w.alloc_string_val(&k);
        let r_k = w.push_root(kv);
        let tv = alloc_type_val(w, RealizedTy::Class(head, Box::new([])));
        let r_tv = w.push_root(tv);
        let view = alloc_kind_view(w, kind, w.get_root(r_tv));
        let r_v = w.push_root(view);
        unsafe { map_set(w, w.get_root(r_map), w.get_root(r_k), w.get_root(r_v)) };
        w.pop_roots_to(iter_mark);
    }
    let res = w.get_root(r_map);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Package.enums(self) -> map<string, reflect.Enum> throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_5_enums")]
pub unsafe extern "C" fn reflect_package_enums(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some(pkg_ptr) = read_package_ptr(w, self_val) else {
        return;
    };
    let pkg = unsafe { pkg_ptr.as_ref() };
    let mut entries: Vec<(String, TypeHead)> = unsafe { pkg.enums.as_slice_unchecked() }
        .iter()
        .map(
            |MapEntry {
                 key: local,
                 value: en_ptr,
             }| {
                let en_ref = unsafe { en_ptr.as_ref() };
                let head = unsafe { TypeHead::new(*en_ref.type_tag(), en_ptr.cast::<Object>()) };
                (format_local_name(local), head)
            },
        )
        .collect();
    entries.sort_by_key(|(_, head)| head.type_tag().raw());

    let mark = w.root_mark();
    let val_ty =
        reflect_class_type_obj(w, "", "Enum").unwrap_or_else(|| w.sentinels().unknown_type);
    let str_ty = w.sentinels().string_type;
    let map_val = w.alloc_map_val(entries.len(), str_ty, val_ty);
    let r_map = w.push_root(map_val);
    for (k, head) in entries {
        let iter_mark = w.root_mark();
        let kv = w.alloc_string_val(&k);
        let r_k = w.push_root(kv);
        let tv = alloc_type_val(w, RealizedTy::Enum(head));
        let r_tv = w.push_root(tv);
        let view = alloc_kind_view(w, TypeKind::Enum, w.get_root(r_tv));
        let r_v = w.push_root(view);
        unsafe { map_set(w, w.get_root(r_map), w.get_root(r_k), w.get_root(r_v)) };
        w.pop_roots_to(iter_mark);
    }
    let res = w.get_root(r_map);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Package.interfaces(self) -> map<string, reflect.Interface> throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_10_interfaces")]
pub unsafe extern "C" fn reflect_package_interfaces(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some(pkg_ptr) = read_package_ptr(w, self_val) else {
        return;
    };
    let pkg = unsafe { pkg_ptr.as_ref() };
    let mut entries: Vec<(String, TypeHead, TypeKind)> =
        unsafe { pkg.interfaces.as_slice_unchecked() }
            .iter()
            .map(
                |MapEntry {
                     key: local,
                     value: if_ptr,
                 }| {
                    let if_ref = unsafe { if_ptr.as_ref() };
                    let kind = if *if_ref.type_args() > 0 || *if_ref.associated_types() > 0 {
                        TypeKind::GenericInterface
                    } else {
                        TypeKind::Interface
                    };
                    let head =
                        unsafe { TypeHead::new(*if_ref.type_tag(), if_ptr.cast::<Object>()) };
                    (format_local_name(local), head, kind)
                },
            )
            .collect();
    entries.sort_by_key(|(_, head, _)| head.type_tag().raw());

    let mark = w.root_mark();
    let val_ty = reflect_class_union_type_obj(w, "Interface", "GenericInterface")
        .unwrap_or_else(|| w.sentinels().unknown_type);
    let str_ty = w.sentinels().string_type;
    let map_val = w.alloc_map_val(entries.len(), str_ty, val_ty);
    let r_map = w.push_root(map_val);
    for (k, head, kind) in entries {
        let iter_mark = w.root_mark();
        let kv = w.alloc_string_val(&k);
        let r_k = w.push_root(kv);
        let tv = alloc_type_val(w, RealizedTy::Interface(head, Box::new([]), Box::new([])));
        let r_tv = w.push_root(tv);
        let view = alloc_kind_view(w, kind, w.get_root(r_tv));
        let r_v = w.push_root(view);
        unsafe { map_set(w, w.get_root(r_map), w.get_root(r_k), w.get_root(r_v)) };
        w.pop_roots_to(iter_mark);
    }
    let res = w.get_root(r_map);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Package.functions(self) -> map<string, reflect.Function> throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_9_functions")]
pub unsafe extern "C" fn reflect_package_functions(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some(pkg_ptr) = read_package_ptr(w, self_val) else {
        return;
    };
    let pkg = unsafe { pkg_ptr.as_ref() };
    let entries: Vec<(String, RealizedTy<TypeHead>)> = listed_functions(&pkg)
        .filter_map(
            |MapEntry {
                 key: local,
                 value: fn_ptr,
             }| {
                let fn_val = unsafe { Value::object(TAG_OBJ_FUNCTION, fn_ptr.cast::<Object>()) };
                let fn_ty = callable_realized_ty(w, fn_val)?;
                Some((format_local_name(local), fn_ty))
            },
        )
        .collect();

    let mark = w.root_mark();
    let val_ty =
        reflect_class_type_obj(w, "", "Function").unwrap_or_else(|| w.sentinels().unknown_type);
    let str_ty = w.sentinels().string_type;
    let map_val = w.alloc_map_val(entries.len(), str_ty, val_ty);
    let r_map = w.push_root(map_val);
    for (k, fn_ty) in entries {
        let iter_mark = w.root_mark();
        let kv = w.alloc_string_val(&k);
        let r_k = w.push_root(kv);
        let tv = alloc_type_val(w, fn_ty);
        let r_tv = w.push_root(tv);
        let view = alloc_kind_view(w, TypeKind::Function, w.get_root(r_tv));
        let r_v = w.push_root(view);
        unsafe { map_set(w, w.get_root(r_map), w.get_root(r_k), w.get_root(r_v)) };
        w.pop_roots_to(iter_mark);
    }
    let res = w.get_root(r_map);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Package.globals(self) -> map<string, unknown> throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_7_globals")]
pub unsafe extern "C" fn reflect_package_globals(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some(pkg_ptr) = read_package_ptr(w, self_val) else {
        return;
    };
    let pkg = unsafe { pkg_ptr.as_ref() };
    let entries: Vec<(String, u32)> = unsafe { pkg.global_slots.as_slice_unchecked() }
        .iter()
        .map(
            |MapEntry {
                 key: local,
                 value: slot,
             }| (format_local_name(local), *slot),
        )
        .collect();

    let mark = w.root_mark();
    let str_ty = w.sentinels().string_type;
    let unk_ty = w.sentinels().unknown_type;
    let map_val = w.alloc_map_val(entries.len(), str_ty, unk_ty);
    let r_map = w.push_root(map_val);
    for (k, slot) in entries {
        let iter_mark = w.root_mark();
        let kv = w.alloc_string_val(&k);
        let r_k = w.push_root(kv);
        // Re-read the global slot AFTER `alloc_string_val` (which may GC-forward globals).
        let gv = read_global_slot(w, slot);
        let r_v = w.push_root(gv);
        unsafe { map_set(w, w.get_root(r_map), w.get_root(r_k), w.get_root(r_v)) };
        w.pop_roots_to(iter_mark);
    }
    let res = w.get_root(r_map);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

fn find_global_impl(
    w: &mut OSWorker,
    self_val: Value,
    name_val: Value,
    expected_val: Value,
    throw_on_missing: bool,
) -> Option<Value> {
    let pkg_ptr = read_package_ptr(w, self_val)?;
    let Some(name_str) = read_string_arg(name_val) else {
        if throw_on_missing {
            throw_not_found(w, "no global named <non-string> in this package");
        }
        return (!throw_on_missing).then_some(Value::NULL);
    };
    let (ns, bare) = parse_local_name(&name_str);
    let pkg = unsafe { pkg_ptr.as_ref() };
    let slots = unsafe { pkg.global_slots.as_slice_unchecked() };
    let Some(MapEntry { value: slot, .. }) = slots
        .iter()
        .find(|MapEntry { key: local, .. }| matches_local(local, ns, bare))
    else {
        if throw_on_missing {
            throw_not_found(w, &format!("no global named {name_str} in this package"));
            return None;
        }
        return Some(Value::NULL);
    };
    let val = read_global_slot(w, *slot);
    let Some(expected_ty) = read_type_ty(expected_val) else {
        throw_user_panic(w, "reflect.Package.find_global: missing type argument `T`");
        return None;
    };
    if !value_fits_ty(w, val, &expected_ty) {
        let got = value_concrete_ty(w, val).map_or_else(|| "unknown".to_owned(), |t| t.to_string());
        throw_type_mismatch(
            w,
            &format!("global `{name_str}` has type `{got}`, expected `{expected_ty}`"),
        );
        return None;
    }
    Some(val)
}

/// `reflect.Package.get_global<T>(self, name: string) -> T throws NotFound | TypeMismatch`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_11_get_uglobal")]
pub unsafe extern "C" fn reflect_package_get_global(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let name_val = unsafe { arg_at(argv, 1) };
    let expected_val = unsafe { arg_at(argv, 2) };
    if let Some(val) = find_global_impl(w, self_val, name_val, expected_val, true)
        && !out.is_null()
    {
        unsafe { *out = val };
    }
}

/// `reflect.Package.find_global<T>(self, name: string) -> T? throws TypeMismatch`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_12_find_uglobal")]
pub unsafe extern "C" fn reflect_package_find_global(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let name_val = unsafe { arg_at(argv, 1) };
    let expected_val = unsafe { arg_at(argv, 2) };
    if let Some(val) = find_global_impl(w, self_val, name_val, expected_val, false)
        && !out.is_null()
    {
        unsafe { *out = val };
    }
}

/// `reflect.Package.diagnostics(self) -> reflect.Diagnostic[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_11_diagnostics")]
pub unsafe extern "C" fn reflect_package_diagnostics(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some(pkg_ptr) = read_package_ptr(w, self_val) else {
        return;
    };
    let diags = program_of(w)
        .map(|p| p.dynamic_packages().package_diagnostics(pkg_ptr))
        .unwrap_or_default();
    let arr = super::alloc_diagnostics_array(w, &diags);
    if !out.is_null() {
        unsafe { *out = arr };
    }
}

/// `reflect.Package._with_types` — dynamic package view synthesis (not supported in static reflection).
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_13__uwith_utypes")]
pub unsafe extern "C" fn reflect_package_with_types(
    worker: *mut OSWorker,
    _argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    throw_user_panic(
        w,
        "reflect.Package.with_types is dynamic reflection and is not yet supported in native AOT",
    );
}

// ============================================================================
// `reflect._render_cause` (`//rust:allow_object_writes` + `//rust:async` fast-path start shim)
// ============================================================================

/// `reflect._render_cause(value: unknown) -> string throws never`
///
/// Exported with the `Bep092CallAbi::Async` start-shim ABI (`fn(worker, argv) -> *mut c_void`):
/// completes synchronously on the optimistic fast path (`async_fast_result` + null op ptr).
#[unsafe(export_name = "__baml_rust_F_7_reflect_0_15__urender_ucause")]
pub unsafe extern "C" fn reflect_render_cause(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let w = unsafe { &mut *worker };
    let val = unsafe { arg_at(argv, 0) };
    let rendered = unsafe { format_value_to_string(w, val) }
        .or_else(|| unsafe { crate::ops::format_value_fast(w, val, true) }.ok())
        .unwrap_or_else(|| "null".to_owned());
    let s = w.alloc_string_val(&rendered);
    w.ext.async_fast_result = s;
    std::ptr::null_mut()
}

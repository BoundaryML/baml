//! Native implementations of `baml_std/reflect/kinds.baml` plus explicit panic
//! stubs for dynamic nominal synthesis (`Class._new`, `Class._extends`,
//! `Class.builder`, `Enum.new`, `Interface.implementation`, `reflect.class.*`,
//! `reflect.interface.Implementation._field`).

use std::ptr::NonNull;

use baml_type::{
    Freshness, HeadDisplay, Literal, RealizedTy, accepts_null::accepts_null,
    normalize::TypeContext, type_kind::TypeKind,
};
use bex2_abi::{
    OSWorker, TAG_OBJ_FUNCTION, enum_variant_to_value, instance_slots_ptr, tuple_data_ptr,
    value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    BoundMethodObject, ClassKind, ClassObject, ClosureObject, EnumVariantObject, InstanceObject,
    Object, ObjectLayout, RawFunctionObject, RealizedFunctionObject, TagEntry, ThinPtr,
    TupleObject, TypeHead, TypeObject, Value,
};

use crate::{
    ops::{alloc_num_bigint, array_push, bigint_to_num, read_str},
    reflect::{
        alloc_instance_with_fields, alloc_kind_view, alloc_type_val,
        callable::alloc_realized_fn_val,
        kind_class_name, program_of, read_array_elements, read_string_map_entries, read_type_ty,
        throw_compilation_error, throw_invalid_argument,
        type_context::{
            RuntimeTypeContext, as_class_ptr, as_enum_ptr, as_interface_ptr, as_type_alias_ref,
        },
        type_val_to_ptr, value_concrete_ty, value_fits_ty, view_type_val,
    },
};

#[inline]
unsafe fn arg_at(argv: *const Value, idx: usize) -> Value {
    if argv.is_null() {
        Value::NULL
    } else {
        unsafe { *argv.add(idx) }
    }
}

#[derive(Clone, Copy)]
enum ContainerKind {
    List,
    Map,
    Tuple(usize),
}

fn container_hint(
    ctx: RuntimeTypeContext<'_>,
    got: &RealizedTy<TypeHead>,
    expected: &RealizedTy<TypeHead>,
) -> String {
    let (kind, rule) = match got {
        RealizedTy::List(_) => (
            ContainerKind::List,
            "a list keeps the element type it was built with",
        ),
        RealizedTy::Map { .. } => (
            ContainerKind::Map,
            "a map keeps the key and value types it was built with",
        ),
        RealizedTy::Tuple(slots) => (
            ContainerKind::Tuple(slots.len()),
            "a tuple keeps the slot types it was built with",
        ),
        _ => return String::new(),
    };
    let mut wanted = Vec::new();
    same_kind_containers(ctx, expected.as_ty(), kind, &mut Vec::new(), &mut wanted);
    if wanted.is_empty() {
        return String::new();
    }
    let wanted = wanted
        .iter()
        .map(|ty| format!("`{ty}`"))
        .collect::<Vec<_>>()
        .join(" or ");
    format!(": {rule}; build it as {wanted} first")
}

fn same_kind_containers(
    ctx: RuntimeTypeContext<'_>,
    ty: &baml_type::Ty<TypeHead>,
    kind: ContainerKind,
    within: &mut Vec<TypeHead>,
    out: &mut Vec<baml_type::Ty<TypeHead>>,
) {
    match (ty, kind) {
        (baml_type::Ty::List(_), ContainerKind::List)
        | (baml_type::Ty::Map { .. }, ContainerKind::Map) => out.push(ty.clone()),
        (baml_type::Ty::Tuple(slots), ContainerKind::Tuple(arity)) if slots.len() == arity => {
            out.push(ty.clone());
        }
        (baml_type::Ty::Union(members), _) => {
            for member in members {
                same_kind_containers(ctx, member, kind, within, out);
            }
        }
        (baml_type::Ty::TypeAlias(head), _) if !within.contains(head) => {
            within.push(*head);
            if let Some(definition) = ctx.alias_def(head) {
                same_kind_containers(ctx, &definition, kind, within, out);
            }
        }
        _ => {}
    }
}

macro_rules! export_as_type {
    ($fn_name:ident, $export:literal, $kind:ident) => {
        #[unsafe(export_name = $export)]
        pub unsafe extern "C" fn $fn_name(
            worker: *mut OSWorker,
            argv: *const Value,
            out: *mut Value,
        ) {
            if !out.is_null() {
                unsafe { *out = Value::NULL };
            }
            let w = unsafe { &mut *worker };
            let self_val = unsafe { arg_at(argv, 0) };
            let Some((ty_val, _)) = view_type_val(w, self_val, TypeKind::$kind) else {
                return;
            };
            if !out.is_null() {
                unsafe { *out = ty_val };
            }
        }
    };
}

macro_rules! export_dynamic_panic_stub {
    ($fn_name:ident, $export:literal, $baml_name:literal) => {
        #[unsafe(export_name = $export)]
        pub unsafe extern "C" fn $fn_name(
            worker: *mut OSWorker,
            _argv: *const Value,
            out: *mut Value,
        ) {
            if !out.is_null() {
                unsafe { *out = Value::NULL };
            }
            let w = unsafe { &mut *worker };
            crate::reflect::throw_user_panic(
                w,
                concat!(
                    "dynamic reflection `",
                    $baml_name,
                    "` is not yet implemented in native AOT"
                ),
            );
        }
    };
}

// ============================================================================
// `_as_type` for all 14 kind views
// ============================================================================

export_as_type!(
    reflect_class_as_type,
    "__baml_rust_M_7_reflect_0_5_Class_10__uas_utype",
    Class
);
export_as_type!(
    reflect_generic_class_as_type,
    "__baml_rust_M_7_reflect_0_12_GenericClass_10__uas_utype",
    GenericClass
);
export_as_type!(
    reflect_enum_as_type,
    "__baml_rust_M_7_reflect_0_4_Enum_10__uas_utype",
    Enum
);
export_as_type!(
    reflect_enum_variant_as_type,
    "__baml_rust_M_7_reflect_0_11_EnumVariant_10__uas_utype",
    EnumVariant
);
export_as_type!(
    reflect_union_as_type,
    "__baml_rust_M_7_reflect_0_5_Union_10__uas_utype",
    Union
);
export_as_type!(
    reflect_literal_as_type,
    "__baml_rust_M_7_reflect_0_7_Literal_10__uas_utype",
    Literal
);
export_as_type!(
    reflect_array_as_type,
    "__baml_rust_M_7_reflect_0_5_Array_10__uas_utype",
    Array
);
export_as_type!(
    reflect_map_as_type,
    "__baml_rust_M_7_reflect_0_3_Map_10__uas_utype",
    Map
);
export_as_type!(
    reflect_interface_as_type,
    "__baml_rust_M_7_reflect_0_9_Interface_10__uas_utype",
    Interface
);
export_as_type!(
    reflect_generic_interface_as_type,
    "__baml_rust_M_7_reflect_0_16_GenericInterface_10__uas_utype",
    GenericInterface
);
export_as_type!(
    reflect_primitive_as_type,
    "__baml_rust_M_7_reflect_0_9_Primitive_10__uas_utype",
    Primitive
);
export_as_type!(
    reflect_function_as_type,
    "__baml_rust_M_7_reflect_0_8_Function_10__uas_utype",
    Function
);
export_as_type!(
    reflect_tuple_as_type,
    "__baml_rust_M_7_reflect_0_5_Tuple_10__uas_utype",
    Tuple
);
export_as_type!(
    reflect_type_alias_as_type,
    "__baml_rust_M_7_reflect_0_9_TypeAlias_10__uas_utype",
    TypeAlias
);

// ============================================================================
// `reflect.Class`
// ============================================================================

export_dynamic_panic_stub!(
    reflect_class_new,
    "__baml_rust_M_7_reflect_0_5_Class_5__unew",
    "reflect.Class._new"
);
export_dynamic_panic_stub!(
    reflect_class_extends,
    "__baml_rust_M_7_reflect_0_5_Class_9__uextends",
    "reflect.Class._extends"
);
export_dynamic_panic_stub!(
    reflect_class_builder,
    "__baml_rust_M_7_reflect_0_5_Class_7_builder",
    "reflect.Class.builder"
);

#[derive(Debug)]
struct FieldSpec {
    name: String,
    ty: RealizedTy<TypeHead>,
}

/// `reflect.Class.fields(self) -> reflect.class.Field[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_6_fields")]
pub unsafe extern "C" fn reflect_class_fields(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((ty_val, ty)) = view_type_val(w, self_val, TypeKind::Class) else {
        return;
    };
    let RealizedTy::Class(head, type_args) = ty else {
        unreachable!("Class-kind type must be RealizedTy::Class");
    };
    let cls_ptr = as_class_ptr(head).expect("Class head must point to ClassObject");
    let field_cls = program_of(w)
        .and_then(|p| p.find_reflect_class("class", "Field"))
        .expect("reflect.class.Field missing from static metadata");

    let ctx = RuntimeTypeContext::from_worker(w);
    let cls_ref = unsafe { cls_ptr.as_ref() };
    let field_specs: Vec<FieldSpec> = cls_ref
        .fields()
        .iter()
        .map(|f| {
            let fty =
                f.ty.substitute(&type_args, &ctx)
                    .unwrap_or(RealizedTy::Unknown);
            FieldSpec {
                name: (*f.name).to_owned(),
                ty: fty,
            }
        })
        .collect();

    let mark = w.root_mark();
    let r_owner_ty = w.push_root(ty_val);
    let elem_ty = {
        let fcls_ref = unsafe { field_cls.as_ref() };
        let fhead = unsafe { TypeHead::new(*fcls_ref.type_tag(), field_cls.cast::<Object>()) };
        w.alloc_type(None, RealizedTy::Class(fhead, Box::new([])))
    };
    let arr = w.alloc_array_val(field_specs.len(), elem_ty);
    let r_arr = w.push_root(arr);

    for (idx, spec) in field_specs.into_iter().enumerate() {
        let iter_mark = w.root_mark();
        let name_v = w.alloc_string_val(&spec.name);
        let r_name = w.push_root(name_v);
        let ty_v = alloc_type_val(w, spec.ty);
        let r_ty = w.push_root(ty_v);
        let fields = [
            w.get_root(r_name),
            w.get_root(r_ty),
            Value::NULL, // `_owner`: ownerless type-side descriptor
            w.get_root(r_owner_ty),
            Value::int(i64::try_from(idx).unwrap_or(i64::MAX)),
        ];
        let field_inst = alloc_instance_with_fields(w, field_cls, &[], &fields);
        let r_inst = w.push_root(field_inst);
        unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_inst)) };
        w.pop_roots_to(iter_mark);
    }

    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Class.class_kind(self) -> reflect.class.Kind throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_11_class_ukind")]
pub unsafe extern "C" fn reflect_class_class_kind(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Class) else {
        return;
    };
    let RealizedTy::Class(head, _) = ty else {
        unreachable!("Class-kind type must be RealizedTy::Class");
    };
    let cls_ptr = as_class_ptr(head).expect("Class head must point to ClassObject");
    let is_rust = unsafe { cls_ptr.as_ref().kind().contains(ClassKind::RUST) };
    let variant_name = if is_rust { "Rust" } else { "Baml" };
    let kind_enum = program_of(w)
        .and_then(|p| p.find_reflect_enum("class", "Kind"))
        .expect("reflect.class.Kind enum missing from static metadata");
    let enum_ref = unsafe { kind_enum.as_ref() };
    let vptr = enum_ref
        .variants()
        .iter()
        .copied()
        .find(|v| {
            let vr = unsafe { v.as_ref() };
            &*vr.name == variant_name
        })
        .unwrap_or_else(|| panic!("reflect.class.Kind.{variant_name} variant missing"));
    let res = unsafe { enum_variant_to_value(vptr) };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Class.type_args(self) -> reflect.Type[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_10_type_uargs")]
pub unsafe extern "C" fn reflect_class_type_args(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Class) else {
        return;
    };
    let RealizedTy::Class(_, args) = ty else {
        unreachable!("Class-kind type must be RealizedTy::Class");
    };
    let mark = w.root_mark();
    let type_elem_ty = w.sentinels().type_type;
    let arr = w.alloc_array_val(args.len(), type_elem_ty);
    let r_arr = w.push_root(arr);
    for arg_ty in args {
        let iter_mark = w.root_mark();
        let arg_val = alloc_type_val(w, arg_ty);
        let r_arg = w.push_root(arg_val);
        unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_arg)) };
        w.pop_roots_to(iter_mark);
    }
    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Class.same_declaration(self, other: reflect.Class) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_17_same_udeclaration")]
pub unsafe extern "C" fn reflect_class_same_declaration(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let other_val = unsafe { arg_at(argv, 1) };
    let Some((_, self_ty)) = view_type_val(w, self_val, TypeKind::Class) else {
        return;
    };
    let Some((_, other_ty)) = view_type_val(w, other_val, TypeKind::Class) else {
        return;
    };
    let (RealizedTy::Class(head_a, _), RealizedTy::Class(head_b, _)) = (self_ty, other_ty) else {
        unreachable!("Class-kind type must be RealizedTy::Class");
    };
    if !out.is_null() {
        unsafe { *out = Value::boolean(head_a == head_b) };
    }
}

/// `reflect.Class.declaration_name(self) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_17_declaration_uname")]
pub unsafe extern "C" fn reflect_class_declaration_name(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Class) else {
        return;
    };
    let RealizedTy::Class(head, _) = ty else {
        unreachable!("Class-kind type must be RealizedTy::Class");
    };
    let display = head.head_display_name();
    let s = w.alloc_string_val(&display);
    if !out.is_null() {
        unsafe { *out = s };
    }
}

/// `reflect.Class.get_field<T>(value: unknown, name: string) -> T throws reflect.errors.CompilationError`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_10_get_ufield")]
pub unsafe extern "C" fn reflect_class_get_field(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let val = unsafe { arg_at(argv, 0) };
    let name_val = unsafe { arg_at(argv, 1) };
    let expected_ty_val = unsafe { arg_at(argv, 2) };

    let Some(expected) = read_type_ty(expected_ty_val) else {
        throw_compilation_error(w, "E0001", "reflect.Class.get_field: missing type argument");
        return;
    };
    let Some(field_name) = (unsafe { read_str(name_val) }).map(str::to_owned) else {
        throw_compilation_error(
            w,
            "E0001",
            "reflect.Class.get_field: field name must be a string",
        );
        return;
    };

    if unsafe { value_layout(val) } != Some(ObjectLayout::Instance) {
        throw_compilation_error(
            w,
            "E0001",
            &format!("cannot read field `{field_name}` from non-class value"),
        );
        return;
    }

    let raw = value_as_raw_ptr(val);
    let inst_ptr =
        unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let inst_ref = unsafe { inst_ptr.as_ref() };
    let cls_ptr = *inst_ref.class();
    let cls_ref = unsafe { cls_ptr.as_ref() };
    let ta_count = usize::from(*inst_ref.type_args());
    let cls_head = unsafe { TypeHead::new(*cls_ref.type_tag(), cls_ptr.cast::<Object>()) };
    let cls_name = baml_type::HeadDisplay::head_display_name(&cls_head);

    let Some(field_idx) = cls_ref
        .fields()
        .iter()
        .position(|f| &*f.name == field_name.as_str())
    else {
        throw_compilation_error(
            w,
            "E0001",
            &format!("class `{cls_name}` has no field `{field_name}`"),
        );
        return;
    };

    let slots = unsafe { instance_slots_ptr(raw) };
    let field_val = unsafe { (*slots.add(ta_count + field_idx)).get_relaxed() };

    if !value_fits_ty(w, field_val, &expected) {
        let got =
            value_concrete_ty(w, field_val).map_or_else(|| "unknown".to_owned(), |t| t.to_string());
        throw_compilation_error(
            w,
            "E0001",
            &format!("field `{cls_name}.{field_name}` has type `{got}`, expected `{expected}`"),
        );
        return;
    }

    if !out.is_null() {
        unsafe { *out = field_val };
    }
}

/// `reflect.Class.instantiate<T>(fields: map<string, unknown>) -> T throws reflect.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_11_instantiate")]
pub unsafe extern "C" fn reflect_class_instantiate(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let fields_map = unsafe { arg_at(argv, 0) };
    let class_ty_val = unsafe { arg_at(argv, 1) };

    let Some(class_ty) = read_type_ty(class_ty_val) else {
        throw_invalid_argument(w, "reflect.Class.instantiate: missing type argument");
        return;
    };
    let RealizedTy::Class(head, type_args) = &class_ty else {
        throw_invalid_argument(
            w,
            &format!("reflect.Class.instantiate expects a class type, got `{class_ty}`"),
        );
        return;
    };
    let Some(cls_ptr) = as_class_ptr(*head) else {
        throw_invalid_argument(
            w,
            &format!("reflect.Class.instantiate expects a class type, got `{class_ty}`"),
        );
        return;
    };

    // Refuse reflection kind view classes (`reflect.Class`, `reflect.Enum`, etc.).
    if let Some(prog) = program_of(w)
        && TypeKind::ALL
            .iter()
            .any(|k| prog.find_reflect_class("", kind_class_name(*k)) == Some(cls_ptr))
    {
        throw_invalid_argument(
            w,
            &format!(
                "reflect.Class.instantiate cannot build `{class_ty}`: reflection kinds are obtained from a type value"
            ),
        );
        return;
    }

    let cls_ref = unsafe { cls_ptr.as_ref() };
    if cls_ref.kind().contains(ClassKind::RUST) {
        throw_invalid_argument(
            w,
            &format!(
                "reflect.Class.instantiate cannot build `{class_ty}`: its state is the runtime's own, which only the class's own functions create"
            ),
        );
        return;
    }
    let param_count = usize::from(*cls_ref.type_args());
    if type_args.len() != param_count {
        throw_invalid_argument(
            w,
            &format!(
                "reflect.Class.instantiate expects {param_count} type arguments for `{class_ty}`, got {}",
                type_args.len()
            ),
        );
        return;
    }

    let Some(provided) = read_string_map_entries(w, fields_map) else {
        throw_invalid_argument(
            w,
            "reflect.Class.instantiate expects a map<string, unknown>",
        );
        return;
    };

    let ctx = RuntimeTypeContext::from_worker(w);
    let declared: Vec<(String, RealizedTy<TypeHead>, bool)> = cls_ref
        .fields()
        .iter()
        .map(|f| {
            let fty =
                f.ty.substitute(type_args, &ctx)
                    .unwrap_or(RealizedTy::Unknown);
            let nullable = accepts_null(fty.as_ty(), &|h| ctx.alias_def(h));
            ((*f.name).to_owned(), fty, nullable)
        })
        .collect();

    // Check unknown keys first or after field matching (matching VM order).
    let mut field_vals = Vec::with_capacity(declared.len());
    for (fname, fty, nullable) in &declared {
        match provided.iter().find(|(k, _)| k == fname) {
            Some((_, v)) if value_fits_ty(w, *v, fty) => {
                field_vals.push(*v);
            }
            Some((_, v)) => {
                let got_ty = value_concrete_ty(w, *v);
                let got = got_ty.as_ref().map_or_else(
                    || "a value with no BAML type".to_owned(),
                    |t| format!("`{t}`"),
                );
                let hint = got_ty
                    .as_ref()
                    .map_or_else(String::new, |g| container_hint(ctx, g, fty));
                throw_invalid_argument(
                    w,
                    &format!(
                        "reflect.Class.instantiate: field `{class_ty}.{fname}` expects `{fty}`, got {got}{hint}"
                    ),
                );
                return;
            }
            None if *nullable => {
                field_vals.push(Value::NULL);
            }
            None => {
                throw_invalid_argument(
                    w,
                    &format!(
                        "reflect.Class.instantiate: missing field `{class_ty}.{fname}` of type `{fty}`"
                    ),
                );
                return;
            }
        }
    }
    if let Some((extra_key, _)) = provided
        .iter()
        .find(|(k, _)| !declared.iter().any(|(name, ..)| name == k))
    {
        throw_invalid_argument(
            w,
            &format!("reflect.Class.instantiate: class `{class_ty}` has no field `{extra_key}`"),
        );
        return;
    }

    // Root all field values BEFORE allocating any TypeObjects for generic type args.
    let mark = w.root_mark();
    let field_roots: Vec<usize> = field_vals.iter().map(|&v| w.push_root(v)).collect();
    let mut ta_roots = Vec::with_capacity(type_args.len());
    for ta in type_args {
        let tv = alloc_type_val(w, ta.clone());
        ta_roots.push(w.push_root(tv));
    }
    let rooted_tas: Vec<Value> = ta_roots.iter().map(|&r| w.get_root(r)).collect();
    let rooted_fields: Vec<Value> = field_roots.iter().map(|&r| w.get_root(r)).collect();
    let inst = alloc_instance_with_fields(w, cls_ptr, &rooted_tas, &rooted_fields);
    w.pop_roots_to(mark);

    if !out.is_null() {
        unsafe { *out = inst };
    }
}

// ============================================================================
// `reflect.GenericClass`
// ============================================================================

/// `reflect.GenericClass.declaration_name(self) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_12_GenericClass_17_declaration_uname")]
pub unsafe extern "C" fn reflect_generic_class_declaration_name(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::GenericClass) else {
        return;
    };
    let RealizedTy::Class(head, _) = ty else {
        unreachable!("GenericClass-kind type must be RealizedTy::Class");
    };
    let display = head.head_display_name();
    let s = w.alloc_string_val(&display);
    if !out.is_null() {
        unsafe { *out = s };
    }
}

/// `reflect.GenericClass.type_param_count(self) -> int throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_12_GenericClass_18_type_uparam_ucount")]
pub unsafe extern "C" fn reflect_generic_class_type_param_count(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::int(0) };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::GenericClass) else {
        return;
    };
    let RealizedTy::Class(head, _) = ty else {
        unreachable!("GenericClass-kind type must be RealizedTy::Class");
    };
    let cls_ptr = as_class_ptr(head).expect("GenericClass head must point to ClassObject");
    let count = i64::from(unsafe { *cls_ptr.as_ref().type_args() });
    if !out.is_null() {
        unsafe { *out = Value::int(count) };
    }
}

/// `reflect.GenericClass.class_kind(self) -> reflect.class.Kind throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_12_GenericClass_11_class_ukind")]
pub unsafe extern "C" fn reflect_generic_class_class_kind(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::GenericClass) else {
        return;
    };
    let RealizedTy::Class(head, _) = ty else {
        unreachable!("GenericClass-kind type must be RealizedTy::Class");
    };
    let cls_ptr = as_class_ptr(head).expect("GenericClass head must point to ClassObject");
    let is_rust = unsafe { cls_ptr.as_ref().kind().contains(ClassKind::RUST) };
    let variant_name = if is_rust { "Rust" } else { "Baml" };
    let kind_enum = program_of(w)
        .and_then(|p| p.find_reflect_enum("class", "Kind"))
        .expect("reflect.class.Kind enum missing from static metadata");
    let enum_ref = unsafe { kind_enum.as_ref() };
    let vptr = enum_ref
        .variants()
        .iter()
        .copied()
        .find(|v| {
            let vr = unsafe { v.as_ref() };
            &*vr.name == variant_name
        })
        .unwrap_or_else(|| panic!("reflect.class.Kind.{variant_name} variant missing"));
    let res = unsafe { enum_variant_to_value(vptr) };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.GenericClass.docstring(self) -> string? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_12_GenericClass_9_docstring")]
pub unsafe extern "C" fn reflect_generic_class_docstring(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Class(head, _))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::GenericClass)
    else {
        return;
    };
    let cls_ptr = as_class_ptr(head).expect("GenericClass head must point to ClassObject");
    let doc = unsafe { cls_ptr.as_ref().docstring().as_deref().map(str::to_owned) };
    let res = alloc_opt_docstring(w, doc.as_deref());
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.GenericClass.has_tag<T extends reflect.ClassTag>(self) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_12_GenericClass_8_has_utag")]
pub unsafe extern "C" fn reflect_generic_class_has_tag(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Class(head, _))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::GenericClass)
    else {
        if !out.is_null() {
            unsafe { *out = Value::boolean(false) };
        }
        return;
    };
    let cls_ptr = as_class_ptr(head).expect("GenericClass head must point to ClassObject");
    let tags = unsafe { cls_ptr.as_ref().tags().as_slice_unchecked() };
    let found = find_tag_entry(tags, unsafe { arg_at(argv, 1) }).is_some();
    if !out.is_null() {
        unsafe { *out = Value::boolean(found) };
    }
}

/// `reflect.GenericClass._tag_builder<T extends reflect.ClassTag>(self) -> (() -> T throws never)? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_12_GenericClass_14__utag_ubuilder")]
pub unsafe extern "C" fn reflect_generic_class_tag_builder(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Class(head, _))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::GenericClass)
    else {
        return;
    };
    let cls_ptr = as_class_ptr(head).expect("GenericClass head must point to ClassObject");
    let tags = unsafe { cls_ptr.as_ref().tags().as_slice_unchecked() };
    if let Some(entry) = find_tag_entry(tags, unsafe { arg_at(argv, 1) }) {
        let res = alloc_tag_builder(w, entry);
        if !out.is_null() {
            unsafe { *out = res };
        }
    }
}

/// `reflect.GenericClass._tag_builders(self) -> (() -> reflect.ClassTag throws never)[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_12_GenericClass_15__utag_ubuilders")]
pub unsafe extern "C" fn reflect_generic_class_tag_builders(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Class(head, _))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::GenericClass)
    else {
        return;
    };
    let cls_ptr = as_class_ptr(head).expect("GenericClass head must point to ClassObject");
    let tags = unsafe { cls_ptr.as_ref().tags().as_slice_unchecked() };
    let res = alloc_tag_builders_array(w, tags, "ClassTag");
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.GenericClass.same_declaration(self, other: reflect.GenericClass) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_12_GenericClass_17_same_udeclaration")]
pub unsafe extern "C" fn reflect_generic_class_same_declaration(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let other_val = unsafe { arg_at(argv, 1) };
    let Some((_, self_ty)) = view_type_val(w, self_val, TypeKind::GenericClass) else {
        return;
    };
    let Some((_, other_ty)) = view_type_val(w, other_val, TypeKind::GenericClass) else {
        return;
    };
    let (RealizedTy::Class(head_a, _), RealizedTy::Class(head_b, _)) = (self_ty, other_ty) else {
        unreachable!("GenericClass-kind type must be RealizedTy::Class");
    };
    if !out.is_null() {
        unsafe { *out = Value::boolean(head_a == head_b) };
    }
}

// ============================================================================
// `reflect.Enum`
// ============================================================================

export_dynamic_panic_stub!(
    reflect_enum_new,
    "__baml_rust_M_7_reflect_0_4_Enum_3_new",
    "reflect.Enum.new"
);

/// `reflect.Enum.get_value(value: unknown) -> string throws reflect.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Enum_10_get_uvalue")]
pub unsafe extern "C" fn reflect_enum_get_value(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let val = unsafe { arg_at(argv, 0) };
    if unsafe { value_layout(val) } != Some(ObjectLayout::EnumVariant) {
        let got = value_concrete_ty(w, val).map_or_else(|| "unknown".to_owned(), |t| t.to_string());
        throw_invalid_argument(
            w,
            &format!("reflect.Enum.get_value expects an enum value, got {got}"),
        );
        return;
    }
    let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
    let vname = unsafe { &*(*ev).name }.to_owned();
    let s = w.alloc_string_val(&vname);
    if !out.is_null() {
        unsafe { *out = s };
    }
}

/// `reflect.Enum.value_of<T>(name: string) -> T throws reflect.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Enum_9_value_uof")]
pub unsafe extern "C" fn reflect_enum_value_of(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let name_val = unsafe { arg_at(argv, 0) };
    let enum_ty_val = unsafe { arg_at(argv, 1) };

    let Some(enum_ty) = read_type_ty(enum_ty_val) else {
        throw_invalid_argument(w, "reflect.Enum.value_of: missing type argument");
        return;
    };
    let RealizedTy::Enum(head) = &enum_ty else {
        throw_invalid_argument(
            w,
            &format!("reflect.Enum.value_of expects an enum type, got `{enum_ty}`"),
        );
        return;
    };
    let Some(en_ptr) = as_enum_ptr(*head) else {
        throw_invalid_argument(
            w,
            &format!("reflect.Enum.value_of expects an enum type, got `{enum_ty}`"),
        );
        return;
    };
    let Some(name) = (unsafe { read_str(name_val) }).map(str::to_owned) else {
        throw_invalid_argument(w, "reflect.Enum.value_of expects a string variant name");
        return;
    };

    let en_ref = unsafe { en_ptr.as_ref() };
    for &vptr in en_ref.variants() {
        let vr = unsafe { vptr.as_ref() };
        if &*vr.name == name.as_str() {
            let v = unsafe { enum_variant_to_value(vptr) };
            if !out.is_null() {
                unsafe { *out = v };
            }
            return;
        }
    }
    let aliased = en_ref.variants().iter().find_map(|&vptr| {
        let vr = unsafe { vptr.as_ref() };
        (vr.attrs.alias.as_deref() == Some(name.as_str())).then(|| (*vr.name).to_owned())
    });
    let msg = match aliased {
        Some(real) => format!(
            "reflect.Enum.value_of: enum `{enum_ty}` has no variant `{name}`; `{name}` is the alias of `{real}`"
        ),
        None => format!("reflect.Enum.value_of: enum `{enum_ty}` has no variant `{name}`"),
    };
    throw_invalid_argument(w, &msg);
}

/// `reflect.Enum.values(self) -> reflect.enum.Value[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Enum_6_values")]
pub unsafe extern "C" fn reflect_enum_values(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((ty_val, ty)) = view_type_val(w, self_val, TypeKind::Enum) else {
        return;
    };
    let RealizedTy::Enum(head) = ty else {
        unreachable!("Enum-kind type must be RealizedTy::Enum");
    };
    let en_ptr = as_enum_ptr(head).expect("Enum head must point to EnumObject");
    let val_cls = program_of(w)
        .and_then(|p| p.find_reflect_class("enum", "Value"))
        .expect("reflect.enum.Value missing from static metadata");

    let en_ref = unsafe { en_ptr.as_ref() };
    let variant_names: Vec<String> = en_ref
        .variants()
        .iter()
        .map(|&vptr| {
            let vr = unsafe { vptr.as_ref() };
            (*vr.name).to_owned()
        })
        .collect();

    let mark = w.root_mark();
    let r_owner_ty = w.push_root(ty_val);
    let elem_ty = {
        let vcls_ref = unsafe { val_cls.as_ref() };
        let vhead = unsafe { TypeHead::new(*vcls_ref.type_tag(), val_cls.cast::<Object>()) };
        w.alloc_type(None, RealizedTy::Class(vhead, Box::new([])))
    };
    let arr = w.alloc_array_val(variant_names.len(), elem_ty);
    let r_arr = w.push_root(arr);

    for (idx, vname) in variant_names.into_iter().enumerate() {
        let iter_mark = w.root_mark();
        let name_v = w.alloc_string_val(&vname);
        let r_name = w.push_root(name_v);
        let row = alloc_instance_with_fields(
            w,
            val_cls,
            &[],
            &[
                w.get_root(r_name),
                w.get_root(r_owner_ty),
                Value::int(i64::try_from(idx).unwrap_or(i64::MAX)),
            ],
        );
        let r_row = w.push_root(row);
        unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_row)) };
        w.pop_roots_to(iter_mark);
    }

    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

// ============================================================================
// `reflect.EnumVariant`
// ============================================================================

/// `reflect.EnumVariant.enum_type(self) -> reflect.Enum throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_11_EnumVariant_10_enum_utype")]
pub unsafe extern "C" fn reflect_enum_variant_enum_type(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::EnumVariant) else {
        return;
    };
    let RealizedTy::EnumVariant(head, _) = ty else {
        unreachable!("EnumVariant-kind type must be RealizedTy::EnumVariant");
    };
    let mark = w.root_mark();
    let enum_ty_val = alloc_type_val(w, RealizedTy::Enum(head));
    let r_ty = w.push_root(enum_ty_val);
    let view = alloc_kind_view(w, TypeKind::Enum, w.get_root(r_ty));
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = view };
    }
}

/// `reflect.EnumVariant.value(self) -> reflect.enum.Value throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_11_EnumVariant_5_value")]
pub unsafe extern "C" fn reflect_enum_variant_value(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::EnumVariant) else {
        return;
    };
    let RealizedTy::EnumVariant(head, vname) = ty else {
        unreachable!("EnumVariant-kind type must be RealizedTy::EnumVariant");
    };
    let en_ptr = as_enum_ptr(head).expect("EnumVariant head must point to EnumObject");
    let en_ref = unsafe { en_ptr.as_ref() };
    let idx = en_ref
        .variants()
        .iter()
        .position(|&vp| unsafe { &*vp.as_ref().name == vname.as_str() })
        .expect("EnumVariant names a declared variant");
    let val_cls = program_of(w)
        .and_then(|p| p.find_reflect_class("enum", "Value"))
        .expect("reflect.enum.Value missing from static metadata");

    let mark = w.root_mark();
    let owner_ty = alloc_type_val(w, RealizedTy::Enum(head));
    let r_owner_ty = w.push_root(owner_ty);
    let name_v = w.alloc_string_val(vname.as_str());
    let r_name = w.push_root(name_v);
    let row = alloc_instance_with_fields(
        w,
        val_cls,
        &[],
        &[
            w.get_root(r_name),
            w.get_root(r_owner_ty),
            Value::int(i64::try_from(idx).unwrap_or(i64::MAX)),
        ],
    );
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = row };
    }
}

/// `reflect.EnumVariant.name(self) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_11_EnumVariant_4_name")]
pub unsafe extern "C" fn reflect_enum_variant_name(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::EnumVariant) else {
        return;
    };
    let RealizedTy::EnumVariant(_, vname) = ty else {
        unreachable!("EnumVariant-kind type must be RealizedTy::EnumVariant");
    };
    let s = w.alloc_string_val(vname.as_str());
    if !out.is_null() {
        unsafe { *out = s };
    }
}

/// `reflect.EnumVariant.variant_value(self) -> unknown throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_11_EnumVariant_14_variant_uvalue")]
pub unsafe extern "C" fn reflect_enum_variant_variant_value(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::EnumVariant) else {
        return;
    };
    let RealizedTy::EnumVariant(head, vname) = ty else {
        unreachable!("EnumVariant-kind type must be RealizedTy::EnumVariant");
    };
    let en_ptr = as_enum_ptr(head).expect("EnumVariant head must point to EnumObject");
    let en_ref = unsafe { en_ptr.as_ref() };
    let vptr = en_ref
        .variants()
        .iter()
        .copied()
        .find(|&vp| unsafe { &*vp.as_ref().name == vname.as_str() })
        .expect("EnumVariant names a declared variant");
    let val = unsafe { enum_variant_to_value(vptr) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

// ============================================================================
// Typed Tags & Docstrings (`Class`, `class.Field`, `Enum`, `enum.Value`)
// ============================================================================

const FIELD_SLOT_OWNER_TY: usize = 3;
/// `reflect.Signature._func`.
const SIGNATURE_SLOT_FUNC: usize = 6;
const FIELD_SLOT_INDEX: usize = 4;
const VALUE_SLOT_OWNER_TY: usize = 1;
const VALUE_SLOT_INDEX: usize = 2;

fn alloc_opt_docstring(w: &mut OSWorker, doc: Option<&str>) -> Value {
    match doc {
        Some(s) => w.alloc_string_val(s),
        None => Value::NULL,
    }
}

/// Extract the target tag class's `TypeTag` from a `reflect.Type` value `T`.
fn target_tag_class_type_tag(tag_ty_val: Value) -> Option<bex2_heap_types::TypeTag> {
    let RealizedTy::Class(head, _) = read_type_ty(tag_ty_val)? else {
        return None;
    };
    Some(head.type_tag())
}

fn find_tag_entry(tags: &[TagEntry], tag_ty_val: Value) -> Option<&TagEntry> {
    let target = target_tag_class_type_tag(tag_ty_val)?;
    tags.iter()
        .find(|entry| unsafe { *entry.tag_class.as_ref().type_tag() } == target)
}

fn alloc_tag_builder(w: &mut OSWorker, entry: &TagEntry) -> Value {
    let raw_fn = entry.build;
    let entry_point = unsafe { raw_fn.as_ref().entry };
    unsafe { alloc_realized_fn_val(w, entry_point, raw_fn, &[], 0) }
}

fn alloc_tag_builders_array(w: &mut OSWorker, tags: &[TagEntry], pos_iface_name: &str) -> Value {
    let mark = w.root_mark();
    let ret_ty = program_of(w)
        .and_then(|p| p.find_reflect_interface("", pos_iface_name))
        .map_or(RealizedTy::Unknown, |iface| {
            let head = unsafe { TypeHead::new(*iface.as_ref().type_tag(), iface.cast::<Object>()) };
            RealizedTy::Interface(head, Box::new([]), Box::new([]))
        });
    let elem_ty = w.alloc_type(
        None,
        RealizedTy::Function {
            params: Box::new([]),
            ret: Box::new(ret_ty),
            throws: Box::new(RealizedTy::Never),
        },
    );
    let arr = w.alloc_array_val(tags.len(), elem_ty);
    let r_arr = w.push_root(arr);
    for entry in tags {
        let iter_mark = w.root_mark();
        let fn_val = alloc_tag_builder(w, entry);
        let r_fn = w.push_root(fn_val);
        unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_fn)) };
        w.pop_roots_to(iter_mark);
    }
    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    res
}

fn read_instance_slot(inst_val: Value, slot: usize) -> Option<Value> {
    if unsafe { value_layout(inst_val) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let raw = value_as_raw_ptr(inst_val);
    let slots = unsafe { instance_slots_ptr(raw) };
    Some(unsafe { (*slots.add(slot)).get_relaxed() })
}

fn read_field_owner(field_val: Value) -> Option<(ThinPtr<ClassObject>, usize)> {
    let owner_ty_val = read_instance_slot(field_val, FIELD_SLOT_OWNER_TY)?;
    let idx = read_instance_slot(field_val, FIELD_SLOT_INDEX)?.as_int()?;
    if idx < 0 {
        return None;
    }
    let RealizedTy::Class(head, _) = read_type_ty(owner_ty_val)? else {
        return None;
    };
    let cls_ptr = as_class_ptr(head)?;
    let idx = usize::try_from(idx).ok()?;
    let count = usize::from(unsafe { *cls_ptr.as_ref().field_count() });
    (idx < count).then_some((cls_ptr, idx))
}

fn read_variant_owner(variant_val: Value) -> Option<ThinPtr<EnumVariantObject>> {
    let owner_ty_val = read_instance_slot(variant_val, VALUE_SLOT_OWNER_TY)?;
    let idx = read_instance_slot(variant_val, VALUE_SLOT_INDEX)?.as_int()?;
    if idx < 0 {
        return None;
    }
    let RealizedTy::Enum(head) = read_type_ty(owner_ty_val)? else {
        return None;
    };
    let en_ptr = as_enum_ptr(head)?;
    let idx = usize::try_from(idx).ok()?;
    let en = unsafe { en_ptr.as_ref() };
    let variants = en.variants();
    variants.get(idx).copied()
}

/// `reflect.Class.docstring(self) -> string? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_9_docstring")]
pub unsafe extern "C" fn reflect_class_docstring(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Class(head, _))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::Class)
    else {
        return;
    };
    let cls_ptr = as_class_ptr(head).expect("Class head must point to ClassObject");
    let doc = unsafe { cls_ptr.as_ref().docstring().as_deref().map(str::to_owned) };
    let res = alloc_opt_docstring(w, doc.as_deref());
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Class.has_tag<T extends reflect.ClassTag>(self) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_8_has_utag")]
pub unsafe extern "C" fn reflect_class_has_tag(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Class(head, _))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::Class)
    else {
        if !out.is_null() {
            unsafe { *out = Value::boolean(false) };
        }
        return;
    };
    let cls_ptr = as_class_ptr(head).expect("Class head must point to ClassObject");
    let tags = unsafe { cls_ptr.as_ref().tags().as_slice_unchecked() };
    let found = find_tag_entry(tags, unsafe { arg_at(argv, 1) }).is_some();
    if !out.is_null() {
        unsafe { *out = Value::boolean(found) };
    }
}

/// `reflect.Class._tag_builder<T extends reflect.ClassTag>(self) -> (() -> T throws never)? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_14__utag_ubuilder")]
pub unsafe extern "C" fn reflect_class_tag_builder(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Class(head, _))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::Class)
    else {
        return;
    };
    let cls_ptr = as_class_ptr(head).expect("Class head must point to ClassObject");
    let tags = unsafe { cls_ptr.as_ref().tags().as_slice_unchecked() };
    if let Some(entry) = find_tag_entry(tags, unsafe { arg_at(argv, 1) }) {
        let res = alloc_tag_builder(w, entry);
        if !out.is_null() {
            unsafe { *out = res };
        }
    }
}

/// `reflect.Class._tag_builders(self) -> (() -> reflect.ClassTag throws never)[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_15__utag_ubuilders")]
pub unsafe extern "C" fn reflect_class_tag_builders(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Class(head, _))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::Class)
    else {
        return;
    };
    let cls_ptr = as_class_ptr(head).expect("Class head must point to ClassObject");
    let tags = unsafe { cls_ptr.as_ref().tags().as_slice_unchecked() };
    let res = alloc_tag_builders_array(w, tags, "ClassTag");
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// The tagged declaration a `reflect.Signature` was read from; `None` for an
/// untagged function's signature, or one built by hand.
fn read_signature_function(sig_val: Value) -> Option<ThinPtr<RawFunctionObject>> {
    function_declaration(read_instance_slot(sig_val, SIGNATURE_SLOT_FUNC)?)
}

/// What `reflect.signature` keeps of `func_val` for tag lookup: its declaration
/// if that has tags, else null. Not the value itself, whose receiver or
/// captures would stay alive and make equal signatures differ.
pub(super) fn signature_tag_source(func_val: Value) -> Value {
    match function_declaration(func_val) {
        Some(func) if !unsafe { func_tags(func) }.is_empty() => unsafe {
            Value::object(TAG_OBJ_FUNCTION, func.cast::<Object>())
        },
        _ => Value::NULL,
    }
}

/// The declaration behind a function value; `None` for what has none.
fn function_declaration(func_val: Value) -> Option<ThinPtr<RawFunctionObject>> {
    let layout = unsafe { value_layout(func_val) }?;
    let raw = NonNull::new(value_as_raw_ptr(func_val).cast())?;
    // SAFETY: each arm casts to the object its layout names.
    unsafe {
        match layout {
            ObjectLayout::RawFunction => Some(ThinPtr::<RawFunctionObject>::from_addr(raw)),
            ObjectLayout::RealizedFunction => Some(
                *ThinPtr::<RealizedFunctionObject>::from_addr(raw)
                    .as_ref()
                    .function(),
            ),
            ObjectLayout::BoundMethod => Some(
                *ThinPtr::<BoundMethodObject>::from_addr(raw)
                    .as_ref()
                    .function(),
            ),
            ObjectLayout::Closure => {
                Some(*ThinPtr::<ClosureObject>::from_addr(raw).as_ref().function())
            }
            _ => None,
        }
    }
}

/// The tags baked on `func`.
///
/// # Safety
///
/// `func` must stay allocated for `'a`. Declarations live in their package's
/// arena, and the caller's signature keeps that reachable.
unsafe fn func_tags<'a>(func: ThinPtr<RawFunctionObject>) -> &'a [TagEntry] {
    unsafe {
        func.addr()
            .cast::<RawFunctionObject>()
            .as_ref()
            .tags
            .as_slice_unchecked()
    }
}

/// `reflect.Signature.has_tag<T extends reflect.FunctionTag>(self) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_9_Signature_8_has_utag")]
pub unsafe extern "C" fn reflect_signature_has_tag(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let found = read_signature_function(unsafe { arg_at(argv, 0) }).is_some_and(|func| {
        let tags = unsafe { func_tags(func) };
        find_tag_entry(tags, unsafe { arg_at(argv, 1) }).is_some()
    });
    if !out.is_null() {
        unsafe { *out = Value::boolean(found) };
    }
}

/// `reflect.Signature._tag_builder<T extends reflect.FunctionTag>(self) -> (() -> T throws never)? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_9_Signature_14__utag_ubuilder")]
pub unsafe extern "C" fn reflect_signature_tag_builder(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some(func) = read_signature_function(unsafe { arg_at(argv, 0) }) else {
        return;
    };
    let tags = unsafe { func_tags(func) };
    if let Some(entry) = find_tag_entry(tags, unsafe { arg_at(argv, 1) }) {
        let res = alloc_tag_builder(w, entry);
        if !out.is_null() {
            unsafe { *out = res };
        }
    }
}

/// `reflect.Signature._tag_builders(self) -> (() -> reflect.FunctionTag throws never)[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_9_Signature_15__utag_ubuilders")]
pub unsafe extern "C" fn reflect_signature_tag_builders(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let func = read_signature_function(unsafe { arg_at(argv, 0) });
    let tags = func.map_or(&[][..], |func| unsafe { func_tags(func) });
    let res = alloc_tag_builders_array(w, tags, "FunctionTag");
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.class.Field.docstring(self) -> string? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_1_5_class_5_Field_9_docstring")]
pub unsafe extern "C" fn reflect_field_docstring(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((cls_ptr, idx)) = read_field_owner(unsafe { arg_at(argv, 0) }) else {
        return;
    };
    let doc = unsafe {
        cls_ptr.as_ref().fields()[idx]
            .docstring
            .as_deref()
            .map(str::to_owned)
    };
    let res = alloc_opt_docstring(w, doc.as_deref());
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.class.Field.has_tag<T extends reflect.FieldTag>(self) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_1_5_class_5_Field_8_has_utag")]
pub unsafe extern "C" fn reflect_field_has_tag(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let found = read_field_owner(unsafe { arg_at(argv, 0) }).is_some_and(|(cls_ptr, idx)| {
        let tags = unsafe { cls_ptr.as_ref().fields()[idx].tags.as_slice_unchecked() };
        find_tag_entry(tags, unsafe { arg_at(argv, 1) }).is_some()
    });
    if !out.is_null() {
        unsafe { *out = Value::boolean(found) };
    }
}

/// `reflect.class.Field._tag_builder<T extends reflect.FieldTag>(self) -> (() -> T throws never)? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_1_5_class_5_Field_14__utag_ubuilder")]
pub unsafe extern "C" fn reflect_field_tag_builder(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((cls_ptr, idx)) = read_field_owner(unsafe { arg_at(argv, 0) }) else {
        return;
    };
    let tags = unsafe { cls_ptr.as_ref().fields()[idx].tags.as_slice_unchecked() };
    if let Some(entry) = find_tag_entry(tags, unsafe { arg_at(argv, 1) }) {
        let res = alloc_tag_builder(w, entry);
        if !out.is_null() {
            unsafe { *out = res };
        }
    }
}

/// `reflect.class.Field._tag_builders(self) -> (() -> reflect.FieldTag throws never)[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_1_5_class_5_Field_15__utag_ubuilders")]
pub unsafe extern "C" fn reflect_field_tag_builders(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let tags = read_field_owner(unsafe { arg_at(argv, 0) })
        .map(|(cls_ptr, idx)| unsafe { cls_ptr.as_ref().fields()[idx].tags.as_slice_unchecked() })
        .unwrap_or(&[]);
    let res = alloc_tag_builders_array(w, tags, "FieldTag");
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Enum.docstring(self) -> string? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Enum_9_docstring")]
pub unsafe extern "C" fn reflect_enum_docstring(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Enum(head))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::Enum)
    else {
        return;
    };
    let en_ptr = as_enum_ptr(head).expect("Enum head must point to EnumObject");
    let doc = unsafe { en_ptr.as_ref().docstring().as_deref().map(str::to_owned) };
    let res = alloc_opt_docstring(w, doc.as_deref());
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Enum.has_tag<T extends reflect.EnumTag>(self) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Enum_8_has_utag")]
pub unsafe extern "C" fn reflect_enum_has_tag(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Enum(head))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::Enum)
    else {
        if !out.is_null() {
            unsafe { *out = Value::boolean(false) };
        }
        return;
    };
    let en_ptr = as_enum_ptr(head).expect("Enum head must point to EnumObject");
    let tags = unsafe { en_ptr.as_ref().tags().as_slice_unchecked() };
    let found = find_tag_entry(tags, unsafe { arg_at(argv, 1) }).is_some();
    if !out.is_null() {
        unsafe { *out = Value::boolean(found) };
    }
}

/// `reflect.Enum._tag_builder<T extends reflect.EnumTag>(self) -> (() -> T throws never)? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Enum_14__utag_ubuilder")]
pub unsafe extern "C" fn reflect_enum_tag_builder(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Enum(head))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::Enum)
    else {
        return;
    };
    let en_ptr = as_enum_ptr(head).expect("Enum head must point to EnumObject");
    let tags = unsafe { en_ptr.as_ref().tags().as_slice_unchecked() };
    if let Some(entry) = find_tag_entry(tags, unsafe { arg_at(argv, 1) }) {
        let res = alloc_tag_builder(w, entry);
        if !out.is_null() {
            unsafe { *out = res };
        }
    }
}

/// `reflect.Enum._tag_builders(self) -> (() -> reflect.EnumTag throws never)[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Enum_15__utag_ubuilders")]
pub unsafe extern "C" fn reflect_enum_tag_builders(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some((_, RealizedTy::Enum(head))) =
        view_type_val(w, unsafe { arg_at(argv, 0) }, TypeKind::Enum)
    else {
        return;
    };
    let en_ptr = as_enum_ptr(head).expect("Enum head must point to EnumObject");
    let tags = unsafe { en_ptr.as_ref().tags().as_slice_unchecked() };
    let res = alloc_tag_builders_array(w, tags, "EnumTag");
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.enum.Value.docstring(self) -> string? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_1_4_enum_5_Value_9_docstring")]
pub unsafe extern "C" fn reflect_variant_docstring(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some(vptr) = read_variant_owner(unsafe { arg_at(argv, 0) }) else {
        return;
    };
    let doc = unsafe { vptr.as_ref().docstring.as_deref().map(str::to_owned) };
    let res = alloc_opt_docstring(w, doc.as_deref());
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.enum.Value.has_tag<T extends reflect.VariantTag>(self) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_1_4_enum_5_Value_8_has_utag")]
pub unsafe extern "C" fn reflect_variant_has_tag(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let found = read_variant_owner(unsafe { arg_at(argv, 0) }).is_some_and(|vptr| {
        let vref = unsafe { vptr.as_ref() };
        let tags = unsafe { vref.tags.as_slice_unchecked() };
        find_tag_entry(tags, unsafe { arg_at(argv, 1) }).is_some()
    });
    if !out.is_null() {
        unsafe { *out = Value::boolean(found) };
    }
}

/// `reflect.enum.Value._tag_builder<T extends reflect.VariantTag>(self) -> (() -> T throws never)? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_1_4_enum_5_Value_14__utag_ubuilder")]
pub unsafe extern "C" fn reflect_variant_tag_builder(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let Some(vptr) = read_variant_owner(unsafe { arg_at(argv, 0) }) else {
        return;
    };
    let vref = unsafe { vptr.as_ref() };
    let tags = unsafe { vref.tags.as_slice_unchecked() };
    if let Some(entry) = find_tag_entry(tags, unsafe { arg_at(argv, 1) }) {
        let res = alloc_tag_builder(w, entry);
        if !out.is_null() {
            unsafe { *out = res };
        }
    }
}

/// `reflect.enum.Value._tag_builders(self) -> (() -> reflect.VariantTag throws never)[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_1_4_enum_5_Value_15__utag_ubuilders")]
pub unsafe extern "C" fn reflect_variant_tag_builders(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let res = if let Some(vptr) = read_variant_owner(unsafe { arg_at(argv, 0) }) {
        let vref = unsafe { vptr.as_ref() };
        let tags = unsafe { vref.tags.as_slice_unchecked() };
        alloc_tag_builders_array(w, tags, "VariantTag")
    } else {
        alloc_tag_builders_array(w, &[], "VariantTag")
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

// ============================================================================
// `reflect.Union`
// ============================================================================

/// `reflect.Union._new(types: reflect.Type[]) -> reflect.Union throws reflect.errors.CompilationError`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Union_5__unew")]
pub unsafe extern "C" fn reflect_union_new(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let arr_val = unsafe { arg_at(argv, 0) };
    let Some(elems) = read_array_elements(arr_val) else {
        throw_compilation_error(w, "E0001", "reflect.Union._new expects an array of types");
        return;
    };
    if elems.is_empty() {
        throw_compilation_error(w, "E0001", "union type must have at least one member");
        return;
    }
    let members: Box<[RealizedTy<TypeHead>]> = elems
        .into_iter()
        .map(|v| read_type_ty(v).unwrap_or(RealizedTy::Unknown))
        .collect();
    let mark = w.root_mark();
    let ty_val = alloc_type_val(w, RealizedTy::Union(members));
    let r_ty = w.push_root(ty_val);
    let view = alloc_kind_view(w, TypeKind::Union, w.get_root(r_ty));
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = view };
    }
}

/// `reflect.Union.member_types(self) -> reflect.Type[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Union_13_member_utypes")]
pub unsafe extern "C" fn reflect_union_member_types(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Union) else {
        return;
    };
    let RealizedTy::Union(members) = ty else {
        unreachable!("Union-kind type must be RealizedTy::Union");
    };
    let mark = w.root_mark();
    let type_elem_ty = w.sentinels().type_type;
    let arr = w.alloc_array_val(members.len(), type_elem_ty);
    let r_arr = w.push_root(arr);
    for m in members {
        let iter_mark = w.root_mark();
        let mv = alloc_type_val(w, m);
        let r_m = w.push_root(mv);
        unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_m)) };
        w.pop_roots_to(iter_mark);
    }
    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

// ============================================================================
// `reflect.Literal`
// ============================================================================

/// `reflect.Literal.new(value: string | int | bigint | bool) -> reflect.Literal throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Literal_3_new")]
pub unsafe extern "C" fn reflect_literal_new(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let val = unsafe { arg_at(argv, 0) };
    let lit = if let Some(n) = val.as_int() {
        Literal::Int(n)
    } else if let Some(b) = val.as_boolean() {
        Literal::Bool(b)
    } else if unsafe { value_layout(val) } == Some(ObjectLayout::BigInt) {
        Literal::Bigint(unsafe { bigint_to_num(val) })
    } else if let Some(s) = unsafe { read_str(val) } {
        Literal::String(s.to_owned())
    } else {
        unreachable!("reflect.Literal.new argument checked statically");
    };
    let mark = w.root_mark();
    let ty_val = alloc_type_val(w, RealizedTy::Literal(lit, Freshness::Regular));
    let r_ty = w.push_root(ty_val);
    let view = alloc_kind_view(w, TypeKind::Literal, w.get_root(r_ty));
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = view };
    }
}

/// `reflect.Literal.value(self) -> string | int | bigint | bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Literal_5_value")]
pub unsafe extern "C" fn reflect_literal_value(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Literal) else {
        return;
    };
    let val = match ty {
        RealizedTy::Literal(lit, _) => match lit {
            Literal::String(s) => w.alloc_string_val(&s),
            Literal::Int(n) => Value::int(n),
            Literal::Bool(b) => Value::boolean(b),
            Literal::Bigint(bi) => alloc_num_bigint(w, &bi),
            Literal::Float(s) => match s.parse::<f64>() {
                Ok(f) => Value::float(f),
                Err(_) => {
                    crate::reflect::throw_user_panic(w, &format!("invalid float literal: `{s}`"));
                    return;
                }
            },
        },
        _ => unreachable!("Literal-kind type must be RealizedTy::Literal"),
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

// ============================================================================
// `reflect.Array`
// ============================================================================

/// `reflect.Array.element_type(self) -> reflect.Type throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Array_13_element_utype")]
pub unsafe extern "C" fn reflect_array_element_type(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Array) else {
        return;
    };
    let RealizedTy::List(elem) = ty else {
        unreachable!("Array-kind type must be RealizedTy::List");
    };
    let res = alloc_type_val(w, *elem);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

// ============================================================================
// `reflect.Map`
// ============================================================================

/// `reflect.Map._new(key: reflect.Type, value: reflect.Type) -> reflect.Map throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_3_Map_5__unew")]
pub unsafe extern "C" fn reflect_map_new(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let key_val = unsafe { arg_at(argv, 0) };
    let val_val = unsafe { arg_at(argv, 1) };
    let key = read_type_ty(key_val).unwrap_or(RealizedTy::Unknown);
    let value = read_type_ty(val_val).unwrap_or(RealizedTy::Unknown);
    let mark = w.root_mark();
    let ty_val = alloc_type_val(
        w,
        RealizedTy::Map {
            key: Box::new(key),
            value: Box::new(value),
        },
    );
    let r_ty = w.push_root(ty_val);
    let view = alloc_kind_view(w, TypeKind::Map, w.get_root(r_ty));
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = view };
    }
}

/// `reflect.Map.key_type(self) -> reflect.Type throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_3_Map_9_key_utype")]
pub unsafe extern "C" fn reflect_map_key_type(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Map) else {
        return;
    };
    let RealizedTy::Map { key, .. } = ty else {
        unreachable!("Map-kind type must be RealizedTy::Map");
    };
    let res = alloc_type_val(w, *key);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Map.value_type(self) -> reflect.Type throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_3_Map_11_value_utype")]
pub unsafe extern "C" fn reflect_map_value_type(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Map) else {
        return;
    };
    let RealizedTy::Map { value, .. } = ty else {
        unreachable!("Map-kind type must be RealizedTy::Map");
    };
    let res = alloc_type_val(w, *value);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

// ============================================================================
// `reflect.Interface`
// ============================================================================

export_dynamic_panic_stub!(
    reflect_interface_implementation,
    "__baml_rust_M_7_reflect_0_9_Interface_14_implementation",
    "reflect.Interface.implementation"
);

/// `reflect.Interface.declaration_name(self) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_9_Interface_17_declaration_uname")]
pub unsafe extern "C" fn reflect_interface_declaration_name(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Interface) else {
        return;
    };
    let RealizedTy::Interface(head, _, _) = ty else {
        unreachable!("Interface-kind type must be RealizedTy::Interface");
    };
    let display = head.head_display_name();
    let s = w.alloc_string_val(&display);
    if !out.is_null() {
        unsafe { *out = s };
    }
}

/// `reflect.Interface.type_args(self) -> reflect.Type[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_9_Interface_10_type_uargs")]
pub unsafe extern "C" fn reflect_interface_type_args(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Interface) else {
        return;
    };
    let RealizedTy::Interface(_, args, _) = ty else {
        unreachable!("Interface-kind type must be RealizedTy::Interface");
    };
    let mark = w.root_mark();
    let type_elem_ty = w.sentinels().type_type;
    let arr = w.alloc_array_val(args.len(), type_elem_ty);
    let r_arr = w.push_root(arr);
    for arg_ty in args {
        let iter_mark = w.root_mark();
        let arg_val = alloc_type_val(w, arg_ty);
        let r_arg = w.push_root(arg_val);
        unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_arg)) };
        w.pop_roots_to(iter_mark);
    }
    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Interface.same_declaration(self, other: reflect.Interface) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_9_Interface_17_same_udeclaration")]
pub unsafe extern "C" fn reflect_interface_same_declaration(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let other_val = unsafe { arg_at(argv, 1) };
    let Some((_, self_ty)) = view_type_val(w, self_val, TypeKind::Interface) else {
        return;
    };
    let Some((_, other_ty)) = view_type_val(w, other_val, TypeKind::Interface) else {
        return;
    };
    let (RealizedTy::Interface(head_a, _, _), RealizedTy::Interface(head_b, _, _)) =
        (self_ty, other_ty)
    else {
        unreachable!("Interface-kind type must be RealizedTy::Interface");
    };
    if !out.is_null() {
        unsafe { *out = Value::boolean(head_a == head_b) };
    }
}

// ============================================================================
// `reflect.GenericInterface`
// ============================================================================

/// `reflect.GenericInterface.declaration_name(self) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_16_GenericInterface_17_declaration_uname")]
pub unsafe extern "C" fn reflect_generic_interface_declaration_name(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::GenericInterface) else {
        return;
    };
    let RealizedTy::Interface(head, _, _) = ty else {
        unreachable!("GenericInterface-kind type must be RealizedTy::Interface");
    };
    let display = head.head_display_name();
    let s = w.alloc_string_val(&display);
    if !out.is_null() {
        unsafe { *out = s };
    }
}

/// `reflect.GenericInterface.type_param_count(self) -> int throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_16_GenericInterface_18_type_uparam_ucount")]
pub unsafe extern "C" fn reflect_generic_interface_type_param_count(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::int(0) };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::GenericInterface) else {
        return;
    };
    let RealizedTy::Interface(head, _, _) = ty else {
        unreachable!("GenericInterface-kind type must be RealizedTy::Interface");
    };
    let iface_ptr =
        as_interface_ptr(head).expect("GenericInterface head must point to InterfaceObject");
    let count = i64::from(unsafe { *iface_ptr.as_ref().type_args() });
    if !out.is_null() {
        unsafe { *out = Value::int(count) };
    }
}

/// `reflect.GenericInterface.same_declaration(self, other: reflect.GenericInterface) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_16_GenericInterface_17_same_udeclaration")]
pub unsafe extern "C" fn reflect_generic_interface_same_declaration(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let other_val = unsafe { arg_at(argv, 1) };
    let Some((_, self_ty)) = view_type_val(w, self_val, TypeKind::GenericInterface) else {
        return;
    };
    let Some((_, other_ty)) = view_type_val(w, other_val, TypeKind::GenericInterface) else {
        return;
    };
    let (RealizedTy::Interface(head_a, _, _), RealizedTy::Interface(head_b, _, _)) =
        (self_ty, other_ty)
    else {
        unreachable!("GenericInterface-kind type must be RealizedTy::Interface");
    };
    if !out.is_null() {
        unsafe { *out = Value::boolean(head_a == head_b) };
    }
}

// ============================================================================
// `reflect.Primitive`
// ============================================================================

/// `reflect.Primitive.kind(self) -> reflect.primitive.Kind throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_9_Primitive_4_kind")]
pub unsafe extern "C" fn reflect_primitive_kind(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Primitive) else {
        return;
    };
    let variant_name = match ty {
        RealizedTy::Int => "Int",
        RealizedTy::Bigint => "Bigint",
        RealizedTy::Float => "Float",
        RealizedTy::String => "String",
        RealizedTy::Bool => "Bool",
        RealizedTy::Null => "Null",
        RealizedTy::Never => "Never",
        RealizedTy::Unknown => "Unknown",
        RealizedTy::Uint8Array => "Uint8Array",
        RealizedTy::Type => "Type",
        RealizedTy::Future(..) => "Future",
        RealizedTy::Resource => "Resource",
        RealizedTy::PromptAst => "PromptAst",
        _ => unreachable!("Primitive-kind type must be a primitive RealizedTy"),
    };
    let kind_enum = program_of(w)
        .and_then(|p| p.find_reflect_enum("primitive", "Kind"))
        .expect("reflect.primitive.Kind enum missing from static metadata");
    let enum_ref = unsafe { kind_enum.as_ref() };
    let vptr = enum_ref
        .variants()
        .iter()
        .copied()
        .find(|v| {
            let vr = unsafe { v.as_ref() };
            &*vr.name == variant_name
        })
        .unwrap_or_else(|| panic!("reflect.primitive.Kind.{variant_name} variant missing"));
    let res = unsafe { enum_variant_to_value(vptr) };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

// ============================================================================
// `reflect.Function`
// ============================================================================

/// `reflect.Function.params(self) -> reflect.function.Parameter[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_8_Function_6_params")]
pub unsafe extern "C" fn reflect_function_params(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Function) else {
        return;
    };
    let RealizedTy::Function { params, .. } = ty else {
        unreachable!("Function-kind type must be RealizedTy::Function");
    };
    let param_cls = program_of(w)
        .and_then(|p| p.find_reflect_class("function", "Parameter"))
        .expect("reflect.function.Parameter missing from static metadata");

    let mark = w.root_mark();
    let elem_ty = {
        let pcls_ref = unsafe { param_cls.as_ref() };
        let phead = unsafe { TypeHead::new(*pcls_ref.type_tag(), param_cls.cast::<Object>()) };
        w.alloc_type(None, RealizedTy::Class(phead, Box::new([])))
    };
    let arr = w.alloc_array_val(params.len(), elem_ty);
    let r_arr = w.push_root(arr);

    for p in params {
        let iter_mark = w.root_mark();
        let name_v = p
            .name
            .as_ref()
            .map_or(Value::NULL, |n| w.alloc_string_val(n.as_str()));
        let r_name = w.push_root(name_v);
        let opt_v = Value::boolean(p.is_optional());
        let ty_v = alloc_type_val(w, p.ty);
        let r_ty = w.push_root(ty_v);
        let row = alloc_instance_with_fields(
            w,
            param_cls,
            &[],
            &[w.get_root(r_name), w.get_root(r_ty), opt_v],
        );
        let r_row = w.push_root(row);
        unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_row)) };
        w.pop_roots_to(iter_mark);
    }

    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Function.return_type(self) -> reflect.Type throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_8_Function_12_return_utype")]
pub unsafe extern "C" fn reflect_function_return_type(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Function) else {
        return;
    };
    let RealizedTy::Function { ret, .. } = ty else {
        unreachable!("Function-kind type must be RealizedTy::Function");
    };
    let res = alloc_type_val(w, *ret);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Function.throws_type(self) -> reflect.Type throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_8_Function_12_throws_utype")]
pub unsafe extern "C" fn reflect_function_throws_type(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Function) else {
        return;
    };
    let RealizedTy::Function { throws, .. } = ty else {
        unreachable!("Function-kind type must be RealizedTy::Function");
    };
    let res = alloc_type_val(w, *throws);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

// ============================================================================
// `reflect.Tuple`
// ============================================================================

/// `reflect.Tuple._new(element_types: reflect.Type[]) -> reflect.Tuple throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Tuple_5__unew")]
pub unsafe extern "C" fn reflect_tuple_new(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let arr_val = unsafe { arg_at(argv, 0) };
    let elems: Box<[RealizedTy<TypeHead>]> = read_array_elements(arr_val)
        .unwrap_or_default()
        .into_iter()
        .map(|v| read_type_ty(v).unwrap_or(RealizedTy::Unknown))
        .collect();
    let mark = w.root_mark();
    let ty_val = alloc_type_val(w, RealizedTy::Tuple(elems));
    let r_ty = w.push_root(ty_val);
    let view = alloc_kind_view(w, TypeKind::Tuple, w.get_root(r_ty));
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = view };
    }
}

/// `reflect.Tuple.instantiate<T>(values: unknown[]) -> T throws reflect.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Tuple_11_instantiate")]
pub unsafe extern "C" fn reflect_tuple_instantiate(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let values_arr = unsafe { arg_at(argv, 0) };
    let tuple_ty_val = unsafe { arg_at(argv, 1) };

    let Some(tuple_ty) = read_type_ty(tuple_ty_val) else {
        throw_invalid_argument(w, "reflect.Tuple.instantiate: missing type argument");
        return;
    };
    let RealizedTy::Tuple(elem_tys) = &tuple_ty else {
        throw_invalid_argument(
            w,
            &format!("reflect.Tuple.instantiate expects a tuple type, got `{tuple_ty}`"),
        );
        return;
    };
    let Some(values) = read_array_elements(values_arr) else {
        throw_invalid_argument(w, "reflect.Tuple.instantiate expects an array of values");
        return;
    };
    if elem_tys.len() != values.len() {
        throw_invalid_argument(
            w,
            &format!(
                "reflect.Tuple.instantiate: `{tuple_ty}` has {} slots, got {} values",
                elem_tys.len(),
                values.len()
            ),
        );
        return;
    }

    let ctx = RuntimeTypeContext::from_worker(w);
    for (idx, (val, ty)) in values.iter().zip(elem_tys.iter()).enumerate() {
        if !value_fits_ty(w, *val, ty) {
            let got_ty = value_concrete_ty(w, *val);
            let got = got_ty.as_ref().map_or_else(
                || "a value with no BAML type".to_owned(),
                |t| format!("`{t}`"),
            );
            let hint = got_ty
                .as_ref()
                .map_or_else(String::new, |g| container_hint(ctx, g, ty));
            throw_invalid_argument(
                w,
                &format!(
                    "reflect.Tuple.instantiate: slot {idx} of `{tuple_ty}` expects `{ty}`, got {got}{hint}"
                ),
            );
            return;
        }
    }

    let mark = w.root_mark();
    let val_roots: Vec<usize> = values.iter().map(|&v| w.push_root(v)).collect();
    let mut ty_roots = Vec::with_capacity(elem_tys.len());
    for ety in elem_tys {
        let tv = alloc_type_val(w, ety.clone());
        ty_roots.push(w.push_root(tv));
    }
    let pairs: Vec<(ThinPtr<TypeObject>, Value)> = ty_roots
        .iter()
        .zip(val_roots.iter())
        .map(|(&tr, &vr)| {
            let tptr = type_val_to_ptr(w.get_root(tr)).expect("allocated TypeObject");
            (tptr, w.get_root(vr))
        })
        .collect();
    let tup_val = w.alloc_tuple_val(&pairs);
    w.pop_roots_to(mark);

    if !out.is_null() {
        unsafe { *out = tup_val };
    }
}

/// `reflect.Tuple.get_element(value: unknown, index: int) -> unknown throws reflect.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Tuple_12_get_uelement")]
pub unsafe extern "C" fn reflect_tuple_get_element(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let val = unsafe { arg_at(argv, 0) };
    let idx_val = unsafe { arg_at(argv, 1) };
    let Some(index) = idx_val.as_int() else {
        throw_invalid_argument(w, "reflect.Tuple.get_element expects an int index");
        return;
    };
    if unsafe { value_layout(val) } != Some(ObjectLayout::Tuple) {
        throw_invalid_argument(w, "reflect.Tuple.get_element expects a tuple value");
        return;
    }
    let raw = value_as_raw_ptr(val);
    let tup = unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    let len = unsafe { *tup.as_ref().len() } as usize;
    let Ok(slot_idx) = usize::try_from(index) else {
        throw_invalid_argument(
            w,
            &format!(
                "reflect.Tuple.get_element: slot {index} is out of range for a tuple of {len} slots"
            ),
        );
        return;
    };
    if slot_idx >= len {
        throw_invalid_argument(
            w,
            &format!(
                "reflect.Tuple.get_element: slot {index} is out of range for a tuple of {len} slots"
            ),
        );
        return;
    }
    let slots = unsafe { tuple_data_ptr(raw) };
    let elem = unsafe { (*slots.add(slot_idx)).value };
    if !out.is_null() {
        unsafe { *out = elem };
    }
}

/// `reflect.Tuple.element_types(self) -> reflect.Type[] throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Tuple_14_element_utypes")]
pub unsafe extern "C" fn reflect_tuple_element_types(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::Tuple) else {
        return;
    };
    let RealizedTy::Tuple(elems) = ty else {
        unreachable!("Tuple-kind type must be RealizedTy::Tuple");
    };
    let mark = w.root_mark();
    let type_elem_ty = w.sentinels().type_type;
    let arr = w.alloc_array_val(elems.len(), type_elem_ty);
    let r_arr = w.push_root(arr);
    for ety in elems {
        let iter_mark = w.root_mark();
        let ev = alloc_type_val(w, ety);
        let r_e = w.push_root(ev);
        unsafe { array_push(w, w.get_root(r_arr), w.get_root(r_e)) };
        w.pop_roots_to(iter_mark);
    }
    let res = w.get_root(r_arr);
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

// ============================================================================
// `reflect.TypeAlias`
// ============================================================================

/// `reflect.TypeAlias.target(self) -> reflect.Type throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_9_TypeAlias_6_target")]
pub unsafe extern "C" fn reflect_type_alias_target(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::TypeAlias) else {
        return;
    };
    let RealizedTy::TypeAlias(head) = ty else {
        unreachable!("TypeAlias-kind type must be RealizedTy::TypeAlias");
    };
    let alias = as_type_alias_ref(head).expect("TypeAlias head must point to TypeAliasObject");
    let target = alias.definition.clone();
    let res = alloc_type_val(w, target);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.TypeAlias.same_declaration(self, other: reflect.TypeAlias) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_9_TypeAlias_17_same_udeclaration")]
pub unsafe extern "C" fn reflect_type_alias_same_declaration(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let other_val = unsafe { arg_at(argv, 1) };
    let Some((_, self_ty)) = view_type_val(w, self_val, TypeKind::TypeAlias) else {
        return;
    };
    let Some((_, other_ty)) = view_type_val(w, other_val, TypeKind::TypeAlias) else {
        return;
    };
    let (RealizedTy::TypeAlias(head_a), RealizedTy::TypeAlias(head_b)) = (self_ty, other_ty) else {
        unreachable!("TypeAlias-kind type must be RealizedTy::TypeAlias");
    };
    if !out.is_null() {
        unsafe { *out = Value::boolean(head_a == head_b) };
    }
}

// ============================================================================
// Dynamic builder & interface-witness panic stubs
// ============================================================================

export_dynamic_panic_stub!(
    reflect_class_builder_field,
    "__baml_rust_M_7_reflect_1_5_class_7_Builder_6__ufield",
    "reflect.class.Builder._field"
);
export_dynamic_panic_stub!(
    reflect_class_builder_fields_from,
    "__baml_rust_M_7_reflect_1_5_class_7_Builder_12_fields_ufrom",
    "reflect.class.Builder.fields_from"
);
export_dynamic_panic_stub!(
    reflect_class_builder_type,
    "__baml_rust_M_7_reflect_1_5_class_7_Builder_4_type",
    "reflect.class.Builder.type"
);
export_dynamic_panic_stub!(
    reflect_class_builder_build,
    "__baml_rust_M_7_reflect_1_5_class_7_Builder_6__ubuild",
    "reflect.class.Builder._build"
);
export_dynamic_panic_stub!(
    reflect_class_pending_array,
    "__baml_rust_M_7_reflect_1_5_class_11_PendingType_5_array",
    "reflect.class.PendingType.array"
);
export_dynamic_panic_stub!(
    reflect_class_pending_optional,
    "__baml_rust_M_7_reflect_1_5_class_11_PendingType_8_optional",
    "reflect.class.PendingType.optional"
);
export_dynamic_panic_stub!(
    reflect_class_pending_union,
    "__baml_rust_M_7_reflect_1_5_class_11_PendingType_6__uunion",
    "reflect.class.PendingType._union"
);
export_dynamic_panic_stub!(
    reflect_class_pending_resolved,
    "__baml_rust_M_7_reflect_1_5_class_11_PendingType_8_resolved",
    "reflect.class.PendingType.resolved"
);
export_dynamic_panic_stub!(
    reflect_interface_impl_field,
    "__baml_rust_M_7_reflect_1_9_interface_14_Implementation_6__ufield",
    "reflect.interface.Implementation._field"
);

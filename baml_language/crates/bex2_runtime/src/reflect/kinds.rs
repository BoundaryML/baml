//! Native implementations of `baml_std/reflect/kinds.baml`. Dynamic nominal
//! synthesis (`Class._new`, `Enum.new`, ...) has none: `classify_builtin` in
//! `baml_native_plan` makes calls to it raise `UNIMPLEMENTED_NATIVE_STDLIB`.

use std::ptr::NonNull;

use baml_type::{
    Freshness, HeadDisplay, Literal, RealizedTy, accepts_null::accepts_null,
    normalize::TypeContext, type_kind::TypeKind,
};
use bex2_abi::{
    OSWorker, TAG_OBJ_ARRAY, TAG_OBJ_FUNCTION, enum_variant_to_value, instance_slots_ptr,
    tuple_data_ptr, value_as_raw_ptr, value_layout, write_out,
};
use bex2_heap_types::{
    BoundMethodObject, ClassKind, ClassObject, ClosureObject, EnumVariantObject, InstanceObject,
    Object, ObjectLayout, RawFunctionObject, RealizedFunctionObject, TagEntry, ThinPtr,
    TupleObject, TypeHead, TypeObject, Value,
};

use crate::{
    MaterializedProgram,
    ops::{alloc_num_bigint, array_push, bigint_to_num, read_str},
    reflect::{
        alloc_instance_with_fields, alloc_kind_view, alloc_type_val, alloc_union_view,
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

// ============================================================================
// `reflect.Class`
// ============================================================================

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
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, res) };
}

/// `reflect.Class.get_field<T>(value: unknown, name: string) -> T throws reflect.errors.CompilationError`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_10_get_ufield")]
pub unsafe extern "C" fn reflect_class_get_field(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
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

    unsafe { write_out(out, field_val) };
}

/// `reflect.Class.instantiate<T>(fields: map<string, unknown>) -> T throws reflect.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Class_11_instantiate")]
pub unsafe extern "C" fn reflect_class_instantiate(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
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
    let cls_ref = unsafe { cls_ptr.as_ref() };
    if cls_ref.package().is_some()
        && *cls_ref.package() == program_of(w).and_then(MaterializedProgram::reflect_package)
        && cls_ref
            .namespace_path()
            .as_deref()
            .is_none_or(str::is_empty)
        && TypeKind::ALL
            .iter()
            .any(|k| *kind_class_name(*k) == **cls_ref.name())
    {
        throw_invalid_argument(
            w,
            &format!(
                "reflect.Class.instantiate cannot build `{class_ty}`: reflection kinds are obtained from a type value"
            ),
        );
        return;
    }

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

    unsafe { write_out(out, inst) };
}

// ============================================================================
// `reflect.Enum`
// ============================================================================

/// `reflect.Enum.get_value(value: unknown) -> string throws reflect.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Enum_10_get_uvalue")]
pub unsafe extern "C" fn reflect_enum_get_value(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, s) };
}

/// `reflect.Enum.value_of<T>(name: string) -> T throws reflect.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Enum_9_value_uof")]
pub unsafe extern "C" fn reflect_enum_value_of(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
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
            unsafe { write_out(out, v) };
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
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, res) };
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
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, view) };
}

/// `reflect.EnumVariant.value(self) -> reflect.enum.Value throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_11_EnumVariant_5_value")]
pub unsafe extern "C" fn reflect_enum_variant_value(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, row) };
}

/// `reflect.EnumVariant.name(self) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_11_EnumVariant_4_name")]
pub unsafe extern "C" fn reflect_enum_variant_name(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some((_, ty)) = view_type_val(w, self_val, TypeKind::EnumVariant) else {
        return;
    };
    let RealizedTy::EnumVariant(_, vname) = ty else {
        unreachable!("EnumVariant-kind type must be RealizedTy::EnumVariant");
    };
    let s = w.alloc_string_val(vname.as_str());
    unsafe { write_out(out, s) };
}

/// `reflect.EnumVariant.variant_value(self) -> unknown throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_11_EnumVariant_14_variant_uvalue")]
pub unsafe extern "C" fn reflect_enum_variant_variant_value(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, val) };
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
    unsafe { write_out(out, Value::NULL) };
    let w = unsafe { &mut *worker };
    let arr_val = unsafe { arg_at(argv, 0) };
    let Some(elems) = read_array_elements(arr_val) else {
        throw_compilation_error(w, "E0001", "reflect.Union._new expects an array of types");
        return;
    };
    if elems.is_empty() {
        throw_compilation_error(
            w,
            "E0160",
            "a runtime union must contain at least one member",
        );
        return;
    }
    let members = elems
        .into_iter()
        .map(|v| read_type_ty(v).unwrap_or(RealizedTy::Unknown))
        .collect();
    let view = alloc_union_view(w, members);
    unsafe { write_out(out, view) };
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
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, view) };
}

/// `reflect.Literal.value(self) -> string | int | bigint | bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Literal_5_value")]
pub unsafe extern "C" fn reflect_literal_value(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, val) };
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
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, view) };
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
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, res) };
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
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, res) };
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
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, view) };
}

/// `reflect.Tuple.instantiate<T>(values: unknown[]) -> T throws reflect.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Tuple_11_instantiate")]
pub unsafe extern "C" fn reflect_tuple_instantiate(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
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

    unsafe { write_out(out, tup_val) };
}

/// `reflect.Tuple.get_element(value: unknown, index: int) -> unknown throws reflect.errors.InvalidArgument`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_5_Tuple_12_get_uelement")]
pub unsafe extern "C" fn reflect_tuple_get_element(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { write_out(out, Value::NULL) };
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
    unsafe { write_out(out, elem) };
}

// ============================================================================
// Exports that differ only in kind, projection, or declaration
// ============================================================================

/// Defines the C symbol `$export`, which stores `$body(worker, argv, ..args)`.
macro_rules! exports {
    ($($(#[$doc:meta])* $export:literal $name:ident = $body:ident($($arg:expr),*);)*) => {$(
        $(#[$doc])*
        #[unsafe(export_name = $export)]
        pub unsafe extern "C" fn $name(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
            unsafe { write_out(out, Value::NULL) };
            let result = $body(unsafe { &mut *worker }, argv $(, $arg)*);
            unsafe { write_out(out, result) };
        }
    )*};
}

/// The type `self`'s view wraps, or `None` with a panic raised.
fn self_ty(w: &mut OSWorker, argv: *const Value, kind: TypeKind) -> Option<RealizedTy<TypeHead>> {
    view_type_val(w, unsafe { arg_at(argv, 0) }, kind).map(|(_, ty)| ty)
}

/// The declaration a view of a nominal `kind` names.
fn decl_head(ty: &RealizedTy<TypeHead>) -> TypeHead {
    match ty {
        RealizedTy::Class(head, _)
        | RealizedTy::Interface(head, ..)
        | RealizedTy::Enum(head)
        | RealizedTy::TypeAlias(head) => *head,
        _ => unreachable!("view kind has no declaration"),
    }
}

fn class_of(ty: &RealizedTy<TypeHead>) -> ThinPtr<ClassObject> {
    as_class_ptr(decl_head(ty)).expect("Class head must point to ClassObject")
}

fn as_type(w: &mut OSWorker, argv: *const Value, kind: TypeKind) -> Value {
    view_type_val(w, unsafe { arg_at(argv, 0) }, kind).map_or(Value::NULL, |(val, _)| val)
}

fn declaration_name(w: &mut OSWorker, argv: *const Value, kind: TypeKind) -> Value {
    let Some(ty) = self_ty(w, argv, kind) else {
        return Value::NULL;
    };
    w.alloc_string_val(&decl_head(&ty).head_display_name())
}

fn same_declaration(w: &mut OSWorker, argv: *const Value, kind: TypeKind) -> Value {
    let Some(ty) = self_ty(w, argv, kind) else {
        return Value::NULL;
    };
    let Some((_, other)) = view_type_val(w, unsafe { arg_at(argv, 1) }, kind) else {
        return Value::NULL;
    };
    Value::boolean(decl_head(&ty) == decl_head(&other))
}

fn type_param_count(w: &mut OSWorker, argv: *const Value, kind: TypeKind) -> Value {
    let Some(ty) = self_ty(w, argv, kind) else {
        return Value::int(0);
    };
    let count = match kind {
        TypeKind::GenericClass => unsafe { *class_of(&ty).as_ref().type_args() },
        _ => {
            let iface = as_interface_ptr(decl_head(&ty)).expect("head must point to an interface");
            unsafe { *iface.as_ref().type_args() }
        }
    };
    Value::int(i64::from(count))
}

fn class_kind(w: &mut OSWorker, argv: *const Value, kind: TypeKind) -> Value {
    let Some(ty) = self_ty(w, argv, kind) else {
        return Value::NULL;
    };
    let is_rust = unsafe { class_of(&ty).as_ref().kind().contains(ClassKind::RUST) };
    reflect_variant(w, "class", "Kind", if is_rust { "Rust" } else { "Baml" })
}

/// The static value `reflect.<namespace>.<enum_name>.<variant>`.
fn reflect_variant(w: &OSWorker, namespace: &str, enum_name: &str, variant: &str) -> Value {
    let kind_enum = program_of(w)
        .and_then(|p| p.find_reflect_enum(namespace, enum_name))
        .unwrap_or_else(|| panic!("reflect.{namespace}.{enum_name} missing from static metadata"));
    let vptr = unsafe { kind_enum.as_ref() }
        .variants()
        .iter()
        .copied()
        .find(|v| unsafe { &*v.as_ref().name == variant })
        .unwrap_or_else(|| panic!("reflect.{namespace}.{enum_name}.{variant} variant missing"));
    unsafe { enum_variant_to_value(vptr) }
}

type Ty = RealizedTy<TypeHead>;

/// The `reflect.Type` that `get` reads off the wrapped type.
fn type_part(w: &mut OSWorker, argv: *const Value, kind: TypeKind, get: fn(Ty) -> Ty) -> Value {
    let Some(ty) = self_ty(w, argv, kind) else {
        return Value::NULL;
    };
    alloc_type_val(w, get(ty))
}

/// The `reflect.Type[]` of the types directly inside the wrapped type.
fn type_parts(w: &mut OSWorker, argv: *const Value, kind: TypeKind) -> Value {
    let Some(ty) = self_ty(w, argv, kind) else {
        return Value::NULL;
    };
    let (RealizedTy::Class(_, parts)
    | RealizedTy::Interface(_, parts, _)
    | RealizedTy::Union(parts)
    | RealizedTy::Tuple(parts)) = ty
    else {
        unreachable!("view kind has no type list");
    };
    // Types are interned and never move, so none needs a root.
    let parts: Vec<Value> = parts.into_iter().map(|ty| alloc_type_val(w, ty)).collect();
    let elem_ty = w.sentinels().type_type;
    let arr = w.alloc_array(elem_ty, &parts);
    unsafe { Value::object(TAG_OBJ_ARRAY, arr.cast::<Object>()) }
}

/// Extends a borrow of part of a declaration.
///
/// # Safety
///
/// `part` must lie in a package arena: those never move their contents, and are
/// released only with the heap.
unsafe fn arena<T: ?Sized>(part: &T) -> &'static T {
    unsafe { &*std::ptr::from_ref(part) }
}

/// What `reflect` can read a docstring and tags from.
#[derive(Clone, Copy)]
enum Declared {
    Class(TypeKind),
    Enum,
    Field,
    Variant,
    Signature,
}

/// The docstring and tags of the declaration `self` describes. Empty for a
/// descriptor that names none, and with a panic raised for a forged view.
///
/// Declarations live in package arenas, which never move their contents.
fn declared(
    w: &mut OSWorker,
    argv: *const Value,
    what: Declared,
) -> (Option<&'static str>, &'static [TagEntry]) {
    let this = unsafe { arg_at(argv, 0) };
    // SAFETY: every part borrowed here belongs to a declaration in a package arena.
    let found = unsafe {
        match what {
            Declared::Class(kind) => self_ty(w, argv, kind).map(|ty| {
                let class = class_of(&ty);
                let class = class.as_ref();
                (arena(class.docstring()).as_deref(), arena(class.tags()))
            }),
            Declared::Enum => self_ty(w, argv, TypeKind::Enum).map(|ty| {
                let en = as_enum_ptr(decl_head(&ty)).expect("Enum head must point to EnumObject");
                let en = en.as_ref();
                (arena(en.docstring()).as_deref(), arena(en.tags()))
            }),
            Declared::Field => read_field_owner(this).map(|(class, idx)| {
                let field = arena(&class.as_ref().fields()[idx]);
                (field.docstring.as_deref(), &field.tags)
            }),
            Declared::Variant => read_variant_owner(this).map(|variant| {
                let variant = arena(&*variant.as_ref());
                (variant.docstring.as_deref(), &variant.tags)
            }),
            Declared::Signature => {
                read_signature_function(this).map(|func| (None, &arena(&*func.as_ref()).tags))
            }
        }
    };
    found.map_or((None, &[]), |(doc, tags)| {
        (doc, unsafe { tags.as_slice_unchecked() })
    })
}

fn docstring(w: &mut OSWorker, argv: *const Value, what: Declared) -> Value {
    match declared(w, argv, what).0 {
        Some(doc) => w.alloc_string_val(doc),
        None => Value::NULL,
    }
}

fn has_tag(w: &mut OSWorker, argv: *const Value, what: Declared) -> Value {
    let tags = declared(w, argv, what).1;
    Value::boolean(find_tag_entry(tags, unsafe { arg_at(argv, 1) }).is_some())
}

fn tag_builder(w: &mut OSWorker, argv: *const Value, what: Declared) -> Value {
    let tags = declared(w, argv, what).1;
    find_tag_entry(tags, unsafe { arg_at(argv, 1) })
        .map_or(Value::NULL, |entry| alloc_tag_builder(w, entry))
}

fn tag_builders(w: &mut OSWorker, argv: *const Value, what: Declared) -> Value {
    let tags = declared(w, argv, what).1;
    if w.has_exception() {
        return Value::NULL;
    }
    let position = match what {
        Declared::Class(_) => "ClassTag",
        Declared::Enum => "EnumTag",
        Declared::Field => "FieldTag",
        Declared::Variant => "VariantTag",
        Declared::Signature => "FunctionTag",
    };
    alloc_tag_builders_array(w, tags, position)
}

exports! {
    "__baml_rust_M_7_reflect_0_5_Class_10__uas_utype"
        reflect_class_as_type = as_type(TypeKind::Class);
    "__baml_rust_M_7_reflect_0_12_GenericClass_10__uas_utype"
        reflect_generic_class_as_type = as_type(TypeKind::GenericClass);
    "__baml_rust_M_7_reflect_0_4_Enum_10__uas_utype"
        reflect_enum_as_type = as_type(TypeKind::Enum);
    "__baml_rust_M_7_reflect_0_11_EnumVariant_10__uas_utype"
        reflect_enum_variant_as_type = as_type(TypeKind::EnumVariant);
    "__baml_rust_M_7_reflect_0_5_Union_10__uas_utype"
        reflect_union_as_type = as_type(TypeKind::Union);
    "__baml_rust_M_7_reflect_0_7_Literal_10__uas_utype"
        reflect_literal_as_type = as_type(TypeKind::Literal);
    "__baml_rust_M_7_reflect_0_5_Array_10__uas_utype"
        reflect_array_as_type = as_type(TypeKind::Array);
    "__baml_rust_M_7_reflect_0_3_Map_10__uas_utype"
        reflect_map_as_type = as_type(TypeKind::Map);
    "__baml_rust_M_7_reflect_0_9_Interface_10__uas_utype"
        reflect_interface_as_type = as_type(TypeKind::Interface);
    "__baml_rust_M_7_reflect_0_16_GenericInterface_10__uas_utype"
        reflect_generic_interface_as_type = as_type(TypeKind::GenericInterface);
    "__baml_rust_M_7_reflect_0_9_Primitive_10__uas_utype"
        reflect_primitive_as_type = as_type(TypeKind::Primitive);
    "__baml_rust_M_7_reflect_0_8_Function_10__uas_utype"
        reflect_function_as_type = as_type(TypeKind::Function);
    "__baml_rust_M_7_reflect_0_5_Tuple_10__uas_utype"
        reflect_tuple_as_type = as_type(TypeKind::Tuple);
    "__baml_rust_M_7_reflect_0_9_TypeAlias_10__uas_utype"
        reflect_type_alias_as_type = as_type(TypeKind::TypeAlias);
    /// `reflect.Class.declaration_name(self) -> string throws never`
    "__baml_rust_M_7_reflect_0_5_Class_17_declaration_uname"
        reflect_class_declaration_name = declaration_name(TypeKind::Class);
    /// `reflect.GenericClass.declaration_name(self) -> string throws never`
    "__baml_rust_M_7_reflect_0_12_GenericClass_17_declaration_uname"
        reflect_generic_class_declaration_name = declaration_name(TypeKind::GenericClass);
    /// `reflect.Interface.declaration_name(self) -> string throws never`
    "__baml_rust_M_7_reflect_0_9_Interface_17_declaration_uname"
        reflect_interface_declaration_name = declaration_name(TypeKind::Interface);
    /// `reflect.GenericInterface.declaration_name(self) -> string throws never`
    "__baml_rust_M_7_reflect_0_16_GenericInterface_17_declaration_uname"
        reflect_generic_interface_declaration_name = declaration_name(TypeKind::GenericInterface);
    /// `reflect.Class.same_declaration(self, other: reflect.Class) -> bool throws never`
    "__baml_rust_M_7_reflect_0_5_Class_17_same_udeclaration"
        reflect_class_same_declaration = same_declaration(TypeKind::Class);
    /// `reflect.GenericClass.same_declaration(self, other: reflect.GenericClass) -> bool throws never`
    "__baml_rust_M_7_reflect_0_12_GenericClass_17_same_udeclaration"
        reflect_generic_class_same_declaration = same_declaration(TypeKind::GenericClass);
    /// `reflect.Interface.same_declaration(self, other: reflect.Interface) -> bool throws never`
    "__baml_rust_M_7_reflect_0_9_Interface_17_same_udeclaration"
        reflect_interface_same_declaration = same_declaration(TypeKind::Interface);
    /// `reflect.GenericInterface.same_declaration(self, other: reflect.GenericInterface) -> bool throws never`
    "__baml_rust_M_7_reflect_0_16_GenericInterface_17_same_udeclaration"
        reflect_generic_interface_same_declaration = same_declaration(TypeKind::GenericInterface);
    /// `reflect.TypeAlias.same_declaration(self, other: reflect.TypeAlias) -> bool throws never`
    "__baml_rust_M_7_reflect_0_9_TypeAlias_17_same_udeclaration"
        reflect_type_alias_same_declaration = same_declaration(TypeKind::TypeAlias);
    /// `reflect.GenericClass.type_param_count(self) -> int throws never`
    "__baml_rust_M_7_reflect_0_12_GenericClass_18_type_uparam_ucount"
        reflect_generic_class_type_param_count = type_param_count(TypeKind::GenericClass);
    /// `reflect.GenericInterface.type_param_count(self) -> int throws never`
    "__baml_rust_M_7_reflect_0_16_GenericInterface_18_type_uparam_ucount"
        reflect_generic_interface_type_param_count = type_param_count(TypeKind::GenericInterface);
    /// `reflect.Class.class_kind(self) -> reflect.class.Kind throws never`
    "__baml_rust_M_7_reflect_0_5_Class_11_class_ukind"
        reflect_class_class_kind = class_kind(TypeKind::Class);
    /// `reflect.GenericClass.class_kind(self) -> reflect.class.Kind throws never`
    "__baml_rust_M_7_reflect_0_12_GenericClass_11_class_ukind"
        reflect_generic_class_class_kind = class_kind(TypeKind::GenericClass);
    /// `reflect.Class.type_args(self) -> reflect.Type[] throws never`
    "__baml_rust_M_7_reflect_0_5_Class_10_type_uargs"
        reflect_class_type_args = type_parts(TypeKind::Class);
    /// `reflect.Interface.type_args(self) -> reflect.Type[] throws never`
    "__baml_rust_M_7_reflect_0_9_Interface_10_type_uargs"
        reflect_interface_type_args = type_parts(TypeKind::Interface);
    /// `reflect.Union.member_types(self) -> reflect.Type[] throws never`
    "__baml_rust_M_7_reflect_0_5_Union_13_member_utypes"
        reflect_union_member_types = type_parts(TypeKind::Union);
    /// `reflect.Tuple.element_types(self) -> reflect.Type[] throws never`
    "__baml_rust_M_7_reflect_0_5_Tuple_14_element_utypes"
        reflect_tuple_element_types = type_parts(TypeKind::Tuple);
    /// `reflect.Array.element_type(self) -> reflect.Type throws never`
    "__baml_rust_M_7_reflect_0_5_Array_13_element_utype"
        reflect_array_element_type = type_part(TypeKind::Array, element_type);
    /// `reflect.Map.key_type(self) -> reflect.Type throws never`
    "__baml_rust_M_7_reflect_0_3_Map_9_key_utype"
        reflect_map_key_type = type_part(TypeKind::Map, map_key);
    /// `reflect.Map.value_type(self) -> reflect.Type throws never`
    "__baml_rust_M_7_reflect_0_3_Map_11_value_utype"
        reflect_map_value_type = type_part(TypeKind::Map, map_value);
    /// `reflect.Function.return_type(self) -> reflect.Type throws never`
    "__baml_rust_M_7_reflect_0_8_Function_12_return_utype"
        reflect_function_return_type = type_part(TypeKind::Function, return_type);
    /// `reflect.Function.throws_type(self) -> reflect.Type throws never`
    "__baml_rust_M_7_reflect_0_8_Function_12_throws_utype"
        reflect_function_throws_type = type_part(TypeKind::Function, throws_type);
    /// `reflect.TypeAlias.target(self) -> reflect.Type throws never`
    "__baml_rust_M_7_reflect_0_9_TypeAlias_6_target"
        reflect_type_alias_target = type_part(TypeKind::TypeAlias, alias_target);
    /// `reflect.Class.docstring(self) -> string? throws never`
    "__baml_rust_M_7_reflect_0_5_Class_9_docstring"
        reflect_class_docstring = docstring(Declared::Class(TypeKind::Class));
    /// `reflect.Class.has_tag<T extends reflect.ClassTag>(self) -> bool throws never`
    "__baml_rust_M_7_reflect_0_5_Class_8_has_utag"
        reflect_class_has_tag = has_tag(Declared::Class(TypeKind::Class));
    /// `reflect.Class._tag_builder<T extends reflect.ClassTag>(self) -> (() -> T throws never)? throws never`
    "__baml_rust_M_7_reflect_0_5_Class_14__utag_ubuilder"
        reflect_class_tag_builder = tag_builder(Declared::Class(TypeKind::Class));
    /// `reflect.Class._tag_builders(self) -> (() -> reflect.ClassTag throws never)[] throws never`
    "__baml_rust_M_7_reflect_0_5_Class_15__utag_ubuilders"
        reflect_class_tag_builders = tag_builders(Declared::Class(TypeKind::Class));
    /// `reflect.GenericClass.docstring(self) -> string? throws never`
    "__baml_rust_M_7_reflect_0_12_GenericClass_9_docstring"
        reflect_generic_class_docstring = docstring(Declared::Class(TypeKind::GenericClass));
    /// `reflect.GenericClass.has_tag<T extends reflect.ClassTag>(self) -> bool throws never`
    "__baml_rust_M_7_reflect_0_12_GenericClass_8_has_utag"
        reflect_generic_class_has_tag = has_tag(Declared::Class(TypeKind::GenericClass));
    /// `reflect.GenericClass._tag_builder<T extends reflect.ClassTag>(self) -> (() -> T throws never)? throws never`
    "__baml_rust_M_7_reflect_0_12_GenericClass_14__utag_ubuilder"
        reflect_generic_class_tag_builder = tag_builder(Declared::Class(TypeKind::GenericClass));
    /// `reflect.GenericClass._tag_builders(self) -> (() -> reflect.ClassTag throws never)[] throws never`
    "__baml_rust_M_7_reflect_0_12_GenericClass_15__utag_ubuilders"
        reflect_generic_class_tag_builders = tag_builders(Declared::Class(TypeKind::GenericClass));
    /// `reflect.Enum.docstring(self) -> string? throws never`
    "__baml_rust_M_7_reflect_0_4_Enum_9_docstring"
        reflect_enum_docstring = docstring(Declared::Enum);
    /// `reflect.Enum.has_tag<T extends reflect.EnumTag>(self) -> bool throws never`
    "__baml_rust_M_7_reflect_0_4_Enum_8_has_utag"
        reflect_enum_has_tag = has_tag(Declared::Enum);
    /// `reflect.Enum._tag_builder<T extends reflect.EnumTag>(self) -> (() -> T throws never)? throws never`
    "__baml_rust_M_7_reflect_0_4_Enum_14__utag_ubuilder"
        reflect_enum_tag_builder = tag_builder(Declared::Enum);
    /// `reflect.Enum._tag_builders(self) -> (() -> reflect.EnumTag throws never)[] throws never`
    "__baml_rust_M_7_reflect_0_4_Enum_15__utag_ubuilders"
        reflect_enum_tag_builders = tag_builders(Declared::Enum);
    /// `reflect.class.Field.docstring(self) -> string? throws never`
    "__baml_rust_M_7_reflect_1_5_class_5_Field_9_docstring"
        reflect_field_docstring = docstring(Declared::Field);
    /// `reflect.class.Field.has_tag<T extends reflect.FieldTag>(self) -> bool throws never`
    "__baml_rust_M_7_reflect_1_5_class_5_Field_8_has_utag"
        reflect_field_has_tag = has_tag(Declared::Field);
    /// `reflect.class.Field._tag_builder<T extends reflect.FieldTag>(self) -> (() -> T throws never)? throws never`
    "__baml_rust_M_7_reflect_1_5_class_5_Field_14__utag_ubuilder"
        reflect_field_tag_builder = tag_builder(Declared::Field);
    /// `reflect.class.Field._tag_builders(self) -> (() -> reflect.FieldTag throws never)[] throws never`
    "__baml_rust_M_7_reflect_1_5_class_5_Field_15__utag_ubuilders"
        reflect_field_tag_builders = tag_builders(Declared::Field);
    /// `reflect.enum.Value.docstring(self) -> string? throws never`
    "__baml_rust_M_7_reflect_1_4_enum_5_Value_9_docstring"
        reflect_variant_docstring = docstring(Declared::Variant);
    /// `reflect.enum.Value.has_tag<T extends reflect.VariantTag>(self) -> bool throws never`
    "__baml_rust_M_7_reflect_1_4_enum_5_Value_8_has_utag"
        reflect_variant_has_tag = has_tag(Declared::Variant);
    /// `reflect.enum.Value._tag_builder<T extends reflect.VariantTag>(self) -> (() -> T throws never)? throws never`
    "__baml_rust_M_7_reflect_1_4_enum_5_Value_14__utag_ubuilder"
        reflect_variant_tag_builder = tag_builder(Declared::Variant);
    /// `reflect.enum.Value._tag_builders(self) -> (() -> reflect.VariantTag throws never)[] throws never`
    "__baml_rust_M_7_reflect_1_4_enum_5_Value_15__utag_ubuilders"
        reflect_variant_tag_builders = tag_builders(Declared::Variant);
    /// `reflect.Signature.has_tag<T extends reflect.FunctionTag>(self) -> bool throws never`
    "__baml_rust_M_7_reflect_0_9_Signature_8_has_utag"
        reflect_signature_has_tag = has_tag(Declared::Signature);
    /// `reflect.Signature._tag_builder<T extends reflect.FunctionTag>(self) -> (() -> T throws never)? throws never`
    "__baml_rust_M_7_reflect_0_9_Signature_14__utag_ubuilder"
        reflect_signature_tag_builder = tag_builder(Declared::Signature);
    /// `reflect.Signature._tag_builders(self) -> (() -> reflect.FunctionTag throws never)[] throws never`
    "__baml_rust_M_7_reflect_0_9_Signature_15__utag_ubuilders"
        reflect_signature_tag_builders = tag_builders(Declared::Signature);
}

fn element_type(ty: Ty) -> Ty {
    let RealizedTy::List(ty) = ty else {
        unreachable!("view kind mismatch");
    };
    *ty
}

fn map_key(ty: Ty) -> Ty {
    let RealizedTy::Map { key: ty, .. } = ty else {
        unreachable!("view kind mismatch");
    };
    *ty
}

fn map_value(ty: Ty) -> Ty {
    let RealizedTy::Map { value: ty, .. } = ty else {
        unreachable!("view kind mismatch");
    };
    *ty
}

fn return_type(ty: Ty) -> Ty {
    let RealizedTy::Function { ret: ty, .. } = ty else {
        unreachable!("view kind mismatch");
    };
    *ty
}

fn throws_type(ty: Ty) -> Ty {
    let RealizedTy::Function { throws: ty, .. } = ty else {
        unreachable!("view kind mismatch");
    };
    *ty
}

#[expect(clippy::needless_pass_by_value, reason = "a `type_part` getter")]
fn alias_target(ty: Ty) -> Ty {
    let alias = as_type_alias_ref(decl_head(&ty)).expect("head must point to a type alias");
    alias.definition.clone()
}

//! Native implementations of `reflect.Type.*` (`baml_std/reflect/type.baml`).

use std::collections::{HashMap, HashSet};

use baml_type::{
    HeadDisplay, RealizedTy, RuntimeTy,
    json_inhabit::{
        JsonClass, JsonDefs, JsonError, JsonField, JsonInhabitance, JsonNaming, JsonStatus,
        JsonVariant,
    },
    template::TyTemplateOrigins,
    type_kind::TypeKind,
};
use bex2_abi::OSWorker;
use bex2_heap_types::{ClassKind, TypeHead, Value};

use crate::reflect::{
    alloc_kind_view, alloc_type_val, classify_native_type, read_string_arg, read_type_ty,
    throw_compilation_error,
    type_context::{RuntimeTypeContext, as_class_ptr, as_enum_ptr, as_type_alias_ref},
    value_concrete_ty,
};

#[inline]
unsafe fn arg_at(argv: *const Value, idx: usize) -> Value {
    if argv.is_null() {
        Value::NULL
    } else {
        unsafe { *argv.add(idx) }
    }
}

/// `reflect.Type.of_value(value: unknown) -> reflect.Type throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_9_of_uvalue")]
pub unsafe extern "C" fn reflect_type_of_value(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let val = unsafe { arg_at(argv, 0) };
    let ty = value_concrete_ty(w, val).unwrap_or(RealizedTy::Unknown);
    let res = alloc_type_val(w, ty);
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// `reflect.Type.array(self) -> reflect.Array throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_5_array")]
pub unsafe extern "C" fn reflect_type_array(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let inner = read_type_ty(self_val).unwrap_or(RealizedTy::Unknown);
    let mark = w.root_mark();
    let arr_ty_val = alloc_type_val(w, RealizedTy::List(Box::new(inner)));
    let r_ty = w.push_root(arr_ty_val);
    let view = alloc_kind_view(w, TypeKind::Array, w.get_root(r_ty));
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = view };
    }
}

/// `reflect.Type.optional(self) -> reflect.Union throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_8_optional")]
pub unsafe extern "C" fn reflect_type_optional(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let ty = read_type_ty(self_val).unwrap_or(RealizedTy::Unknown);
    let mut members = match ty {
        RealizedTy::Union(ms) => ms.into_vec(),
        other => vec![other],
    };
    if !members.iter().any(|m| matches!(m, RealizedTy::Null)) {
        members.push(RealizedTy::Null);
    }
    let mark = w.root_mark();
    let union_ty_val = alloc_type_val(w, RealizedTy::Union(members.into_boxed_slice()));
    let r_ty = w.push_root(union_ty_val);
    let view = alloc_kind_view(w, TypeKind::Union, w.get_root(r_ty));
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = view };
    }
}

/// `reflect.Type.kind(self) -> reflect.TypeKind throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_4_kind")]
pub unsafe extern "C" fn reflect_type_kind(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let ty = read_type_ty(self_val).expect("reflect.Type.kind receiver must be TypeObject");
    let kind = classify_native_type(&ty);
    let mark = w.root_mark();
    let r_self = w.push_root(self_val);
    let view = alloc_kind_view(w, kind, w.get_root(r_self));
    w.pop_roots_to(mark);
    if !out.is_null() {
        unsafe { *out = view };
    }
}

/// `reflect.Type._to_string_impl(self) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_18__uto_ustring_uimpl")]
pub unsafe extern "C" fn reflect_type_to_string_impl(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let text = read_type_ty(self_val).map_or_else(|| "<type: ?>".to_owned(), |ty| ty.to_string());
    let s = w.alloc_string_val(&text);
    if !out.is_null() {
        unsafe { *out = s };
    }
}

/// `reflect.Type._implements(self, other: reflect.Type) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_12__uimplements")]
pub unsafe extern "C" fn reflect_type_implements(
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
    let result = match (read_type_ty(self_val), read_type_ty(other_val)) {
        (Some(self_ty), Some(RealizedTy::Interface(iface_head, iface_args, iface_assoc))) => {
            let ctx = RuntimeTypeContext::from_worker(w);
            ctx.type_implements(&self_ty, iface_head, &iface_args, &iface_assoc)
        }
        _ => false,
    };
    if !out.is_null() {
        unsafe { *out = Value::boolean(result) };
    }
}

/// `reflect.Type._associated_type(self, iface: reflect.Type, name: string) -> reflect.Type? throws never`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_18__uassociated_utype")]
pub unsafe extern "C" fn reflect_type_associated_type(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let iface_val = unsafe { arg_at(argv, 1) };
    let name_val = unsafe { arg_at(argv, 2) };
    let resolved = match (
        read_type_ty(self_val),
        read_type_ty(iface_val),
        read_string_arg(name_val),
    ) {
        (Some(self_ty), Some(RealizedTy::Interface(iface_head, iface_args, _)), Some(name)) => {
            let ctx = RuntimeTypeContext::from_worker(w);
            ctx.associated_type(&self_ty, iface_head, &iface_args, &name)
        }
        _ => None,
    };
    let result = match resolved {
        Some(ty) => alloc_type_val(w, ty),
        None => Value::NULL,
    };
    if !out.is_null() {
        unsafe { *out = result };
    }
}

/// `reflect.Type.to_baml(self) -> string throws reflect.errors.CompilationError`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_8_to_ubaml")]
pub unsafe extern "C" fn reflect_type_to_baml(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some(ty) = read_type_ty(self_val) else {
        throw_compilation_error(w, "E0001", "reflect.Type.to_baml expects a type value");
        return;
    };
    let ctx = RuntimeTypeContext::from_worker(w);
    match render_baml_source(ctx, &ty) {
        Ok(rendered) => {
            let s = w.alloc_string_val(&rendered);
            if !out.is_null() {
                unsafe { *out = s };
            }
        }
        Err(msg) => {
            throw_compilation_error(w, "E0001", &msg);
        }
    }
}

/// `reflect.Type._validate_renderable(self) -> void throws reflect.errors.CompilationError`
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_4_Type_22__uvalidate_urenderable")]
pub unsafe extern "C" fn reflect_type_validate_renderable(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
    let w = unsafe { &mut *worker };
    let self_val = unsafe { arg_at(argv, 0) };
    let Some(ty) = read_type_ty(self_val) else {
        throw_compilation_error(
            w,
            "E0001",
            "reflect.Type._validate_renderable expects a type value",
        );
        return;
    };
    let ctx = RuntimeTypeContext::from_worker(w);
    if let Err(msg) = validate_renderable(ctx, &ty) {
        throw_compilation_error(w, "E0001", &msg);
        return;
    }
    if !out.is_null() {
        unsafe { *out = Value::NULL };
    }
}

// ============================================================================
// Render validation (`JsonInhabitance` + `TyTemplateOrigins`) & `to_baml`
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RealizedClassKey {
    head: TypeHead,
    args: Box<[RealizedTy<TypeHead>]>,
}

struct RenderValidator<'a> {
    ctx: &'a RuntimeTypeContext<'a>,
    by_display_name: HashMap<String, usize>,
    visited_heads: HashSet<usize>,
    class_ancestry: Vec<(RealizedClassKey, TypeHead, usize)>,
    rendered_classes: Vec<RealizedClassKey>,
    rendered_enums: Vec<TypeHead>,
    rendered_aliases: Vec<TypeHead>,
}

impl<'a> RenderValidator<'a> {
    fn new(ctx: &'a RuntimeTypeContext<'a>) -> Self {
        Self {
            ctx,
            by_display_name: HashMap::new(),
            visited_heads: HashSet::new(),
            class_ancestry: Vec::new(),
            rendered_classes: Vec::new(),
            rendered_enums: Vec::new(),
            rendered_aliases: Vec::new(),
        }
    }

    fn check_name(&mut self, head: TypeHead) -> Result<(), String> {
        let addr = head.declaration().addr().as_ptr() as usize;
        let display = head.head_display_name();
        if let Some(&prev) = self.by_display_name.get(&display)
            && prev != addr
        {
            return Err(format!(
                "conflicting definitions share display name `{display}`"
            ));
        }
        self.by_display_name.insert(display, addr);
        Ok(())
    }

    fn visit(
        &mut self,
        ty: &RealizedTy<TypeHead>,
        origins: &TyTemplateOrigins<TypeHead>,
    ) -> Result<(), String> {
        match ty {
            RealizedTy::Class(head, args) => {
                self.check_name(*head)?;
                let flat_args: Box<[RealizedTy<TypeHead>]> = args
                    .iter()
                    .cloned()
                    .map(RealizedTy::flatten_union)
                    .collect();
                let key = RealizedClassKey {
                    head: *head,
                    args: flat_args.clone(),
                };
                if self.class_ancestry.iter().any(|(k, _, _)| k == &key) {
                    return Ok(());
                }
                if let Some(pos) = self
                    .class_ancestry
                    .iter()
                    .rposition(|(_, h, arity)| *h == *head && *arity == flat_args.len())
                    && origins.class_transform_expands(pos, head, flat_args.len())
                {
                    return Err(format!(
                        "generic class `{}` recurses through growing type arguments and cannot be rendered",
                        head.head_display_name()
                    ));
                }
                if self.rendered_classes.contains(&key) {
                    return Ok(());
                }
                let Some(cls_ptr) = as_class_ptr(*head) else {
                    return Ok(());
                };
                let cls = unsafe { cls_ptr.as_ref() };
                self.class_ancestry
                    .push((key.clone(), *head, flat_args.len()));
                for field in cls.fields() {
                    if field.attrs.skip {
                        continue;
                    }
                    if let Ok(fty) = field.ty.substitute(&flat_args, self.ctx) {
                        let next_origins = origins.through_field(head, flat_args.len(), &field.ty);
                        self.visit(&fty, &next_origins)?;
                    }
                }
                self.class_ancestry.pop();
                self.rendered_classes.push(key);
                Ok(())
            }
            RealizedTy::Enum(head) | RealizedTy::EnumVariant(head, _) => {
                self.check_name(*head)?;
                let addr = head.declaration().addr().as_ptr() as usize;
                if self.visited_heads.insert(addr) {
                    self.rendered_enums.push(*head);
                }
                Ok(())
            }
            RealizedTy::TypeAlias(head) => {
                self.check_name(*head)?;
                let addr = head.declaration().addr().as_ptr() as usize;
                if self.visited_heads.insert(addr) {
                    if let Some(alias) = as_type_alias_ref(*head) {
                        self.visit(
                            &alias.definition,
                            &TyTemplateOrigins::opaque(self.class_ancestry.len()),
                        )?;
                    }
                    self.rendered_aliases.push(*head);
                }
                Ok(())
            }
            RealizedTy::List(inner) => self.visit(inner, &origins.list_element()),
            RealizedTy::Map { key, value } => {
                self.visit(key, &origins.map_key())?;
                self.visit(value, &origins.map_value())
            }
            RealizedTy::Tuple(elems) => {
                for (i, e) in elems.iter().enumerate() {
                    self.visit(e, &origins.tuple_element(i))?;
                }
                Ok(())
            }
            RealizedTy::Union(elems) => {
                for (i, e) in elems.iter().enumerate() {
                    self.visit(e, &origins.union_member(i))?;
                }
                Ok(())
            }
            RealizedTy::Function {
                params,
                ret,
                throws,
            } => {
                for p in params {
                    self.visit(&p.ty, origins)?;
                }
                self.visit(ret, origins)?;
                self.visit(throws, origins)
            }
            RealizedTy::Future(ok, err) => {
                self.visit(ok, origins)?;
                self.visit(err, origins)
            }
            RealizedTy::Interface(_, args, assoc) => {
                for a in args {
                    self.visit(a, origins)?;
                }
                for (_, t) in assoc {
                    self.visit(t, origins)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

struct ArenaJsonDefs<'a>(&'a RuntimeTypeContext<'a>);

impl JsonDefs<TypeHead> for ArenaJsonDefs<'_> {
    type Error = String;

    fn class(
        &self,
        head: &TypeHead,
        args: &[RuntimeTy<TypeHead>],
    ) -> Result<JsonClass<TypeHead>, Self::Error> {
        let Some(cls_ptr) = as_class_ptr(*head) else {
            return Err(format!("unknown class `{}`", head.head_display_name()));
        };
        let cls = unsafe { cls_ptr.as_ref() };
        if cls.kind().contains(ClassKind::RUST) {
            return Ok(JsonClass::RuntimeOwned);
        }
        let realized_args: Vec<RealizedTy<TypeHead>> = args
            .iter()
            .map(|a| RealizedTy::try_from(a).unwrap_or(RealizedTy::Unknown))
            .collect();
        let mut fields = Vec::with_capacity(cls.fields().len());
        for f in cls.fields() {
            let fty =
                f.ty.substitute(&realized_args, self.0)
                    .map_err(|_| format!("failed to realize field `{}`", &*f.name))?;
            fields.push(JsonField {
                name: (*f.name).to_owned(),
                alias: f.attrs.alias.as_deref().map(str::to_owned),
                skip: f.attrs.skip,
                ty: fty.as_runtime_ty().clone(),
            });
        }
        Ok(JsonClass::Fields(fields))
    }

    fn variants(&self, head: &TypeHead) -> Result<Vec<JsonVariant>, Self::Error> {
        let Some(en_ptr) = as_enum_ptr(*head) else {
            return Err(format!("unknown enum `{}`", head.head_display_name()));
        };
        let en = unsafe { en_ptr.as_ref() };
        Ok(en
            .variants()
            .iter()
            .map(|v| {
                let vr = unsafe { v.as_ref() };
                JsonVariant {
                    name: (*vr.name).to_owned(),
                    skip: vr.attrs.skip,
                }
            })
            .collect())
    }

    fn alias_target(&self, head: &TypeHead) -> Result<RuntimeTy<TypeHead>, Self::Error> {
        let Some(alias) = as_type_alias_ref(*head) else {
            return Err(format!("unknown type alias `{}`", head.head_display_name()));
        };
        Ok(alias.definition.as_runtime_ty().clone())
    }

    fn opaque(&self, ty: &RuntimeTy<TypeHead>) -> Result<JsonStatus, Self::Error> {
        match ty {
            RuntimeTy::Interface(head, _, _) => Err(format!(
                "interface `{}` cannot be rendered as an output type",
                head.head_display_name()
            )),
            RuntimeTy::Unknown => Err("`unknown` cannot be rendered as an output type".to_owned()),
            _ => Err(format!("`{ty}` cannot be rendered as an output type")),
        }
    }
}

fn validate_renderable(
    ctx: RuntimeTypeContext<'_>,
    ty: &RealizedTy<TypeHead>,
) -> Result<(), String> {
    let mut validator = RenderValidator::new(&ctx);
    validator.visit(ty, &TyTemplateOrigins::default())?;

    if ty.as_runtime_ty().is_unit() {
        return Err(format!(
            "`{ty}` cannot be rendered as a standalone output type"
        ));
    }

    let root_ty = ty.as_runtime_ty();
    let analysis = JsonInhabitance::of(root_ty, &ArenaJsonDefs(&ctx), JsonNaming::Aliased)
        .map_err(|JsonError { error, path }| {
            if path.is_empty() {
                error
            } else {
                format!("{}: {error}", path.join("."))
            }
        })?;

    if analysis.status(root_ty) == JsonStatus::Json || matches!(ty, RealizedTy::Enum(_)) {
        return Ok(());
    }

    let witness = analysis.witness(root_ty);
    Err(format!(
        "type `{ty}` has no JSON form: {}",
        witness.reason()
    ))
}

fn render_baml_source(
    ctx: RuntimeTypeContext<'_>,
    ty: &RealizedTy<TypeHead>,
) -> Result<String, String> {
    use std::fmt::Write as _;

    let mut validator = RenderValidator::new(&ctx);
    validator.visit(ty, &TyTemplateOrigins::default())?;

    let mut sections: Vec<String> = Vec::new();
    for &en_head in &validator.rendered_enums {
        if let Some(en_ptr) = as_enum_ptr(en_head) {
            let en = unsafe { en_ptr.as_ref() };
            let mut buf = format!("enum {} {{\n", en_head.head_display_name());
            for &vptr in en.variants() {
                let vr = unsafe { vptr.as_ref() };
                if vr.attrs.skip {
                    continue;
                }
                let _ = writeln!(buf, "  {}", &*vr.name);
            }
            buf.push('}');
            sections.push(buf);
        }
    }
    for key in &validator.rendered_classes {
        if let Some(cls_ptr) = as_class_ptr(key.head) {
            let cls = unsafe { cls_ptr.as_ref() };
            let name = if key.args.is_empty() {
                key.head.head_display_name()
            } else {
                RealizedTy::Class(key.head, key.args.clone()).to_string()
            };
            let mut buf = format!("class {name} {{\n");
            for f in cls.fields() {
                if f.attrs.skip {
                    continue;
                }
                let fty =
                    f.ty.substitute(&key.args, &ctx)
                        .unwrap_or(RealizedTy::Unknown);
                let _ = writeln!(buf, "  {}: {}", &*f.name, render_ty_source(&fty));
            }
            buf.push('}');
            sections.push(buf);
        }
    }
    for &alias_head in &validator.rendered_aliases {
        if let Some(alias) = as_type_alias_ref(alias_head) {
            sections.push(format!(
                "type {} = {}",
                alias_head.head_display_name(),
                render_ty_source(&alias.definition)
            ));
        }
    }

    let root_is_declared = matches!(ty, RealizedTy::Class(..) | RealizedTy::Enum(..));
    if !root_is_declared {
        sections.push(format!("type RuntimeType = {}", render_ty_source(ty)));
    }
    Ok(sections.join("\n\n"))
}

fn render_ty_source(ty: &RealizedTy<TypeHead>) -> String {
    match ty {
        RealizedTy::Union(members) => {
            let mut non_null: Vec<_> = members.iter().filter(|m| !m.is_null()).collect();
            let has_null = non_null.len() != members.len();
            if has_null && non_null.len() == 1 {
                let member = non_null.pop().expect("length checked");
                let rendered = render_ty_source(member);
                if matches!(member, RealizedTy::Function { .. }) {
                    format!("({rendered})?")
                } else {
                    format!("{rendered}?")
                }
            } else {
                let mut rendered: Vec<String> =
                    non_null.into_iter().map(render_ty_source).collect();
                if has_null {
                    rendered.push("null".to_owned());
                }
                rendered.join(" | ")
            }
        }
        RealizedTy::List(element) => {
            let rendered = render_ty_source(element);
            if matches!(element.as_ref(), RealizedTy::Union(..)) {
                format!("({rendered})[]")
            } else {
                format!("{rendered}[]")
            }
        }
        RealizedTy::Map { key, value, .. } => {
            format!(
                "map<{}, {}>",
                render_ty_source(key),
                render_ty_source(value)
            )
        }
        RealizedTy::Tuple(elements) => {
            baml_type::render_tuple(&elements.iter().map(render_ty_source).collect::<Vec<_>>())
        }
        other => other.to_string(),
    }
}

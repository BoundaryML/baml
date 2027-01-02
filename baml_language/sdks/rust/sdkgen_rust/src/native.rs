//! The native back end (`backend = "native"`): flat Format v7 handles-only
//! codecs and function bodies for a generated SDK that calls a BAML program
//! compiled with `baml build --shared`.
//!
//! Every value crossing the boundary is a single flat non-recursive wire slot:
//! scalars and enums cross inline, and heap objects (`instance`, `list`, `map`,
//! `tuple`, `string`, `bytes`, `bigint`, `function`, `future`, `object`) cross
//! as handles. Native Rust value inputs allocate temporary heap handles via
//! `Writer::alloc_temp_instance` / `Writer::alloc_temp_typed` and release them
//! automatically once the call completes.

use std::{cell::RefCell, collections::HashMap, fmt::Write as _};

use baml_sdkgen_types::{ClassCrossing, ClassProperty, Enum, Name, Ty};
use proc_macro2::TokenStream;
use quote::quote;

use crate::{
    analyze::Analysis,
    idents,
    translate_ty::{self, TyCtx, Unsupported},
    unions::{self, UnionArmKind, UnionEnum},
};

/// The tables `_native.rs` carries, filled while emitting.
#[derive(Default)]
pub(crate) struct Tables {
    /// Qualified library names of the classes and enums with a type number.
    types: Vec<String>,
    /// The same types by their pool names, for their shapes.
    type_names: Vec<Name>,
    type_index: HashMap<Name, usize>,
    /// (qualified library name, shape, of the program's own package) per
    /// called function, by number.
    functions: RefCell<Vec<(String, String, bool)>>,
    /// Fields of every class crossing by its fields, and the variants of
    /// every enum, for shapes.
    class_fields: HashMap<Name, Vec<ClassProperty>>,
    interface_fields: HashMap<Name, Vec<ClassProperty>>,
    enum_variants: HashMap<Name, Vec<String>>,
    /// Classes that cross as a handle (`ClassCrossing::Opaque`).
    opaque: std::collections::HashSet<Name>,
    /// The type parameters of every generic class or interface, in order.
    class_params: HashMap<Name, Vec<String>>,
    /// Every name declared as a type parameter (of a function, a method or
    /// a class). A union generic over any other name is generic over a
    /// callback's error type (an effect parameter), read inline.
    type_param_names: std::collections::HashSet<String>,
}

impl Tables {
    /// Number every emitted class that crosses by its fields, and every
    /// emitted enum, in name order.
    pub(crate) fn new(analysis: &Analysis, pool: &baml_sdkgen_types::SymbolPool) -> Self {
        let mut names: Vec<&Name> = analysis
            .emitted
            .iter()
            .filter(|name| match pool.get(*name) {
                Some(baml_sdkgen_types::Symbol::Class(class)) => {
                    matches!(
                        class.crossing,
                        ClassCrossing::Fields | ClassCrossing::Opaque
                    )
                }
                Some(
                    baml_sdkgen_types::Symbol::Enum(_) | baml_sdkgen_types::Symbol::Interface(_),
                ) => true,
                _ => false,
            })
            .collect();
        names.sort();
        let mut tables = Tables::default();
        for symbol in pool.values() {
            let mut add = |params: &[baml_base::Name]| {
                tables
                    .type_param_names
                    .extend(params.iter().map(|p| p.as_str().to_string()));
            };
            match symbol {
                baml_sdkgen_types::Symbol::Function(f) => add(&f.generic_params),
                baml_sdkgen_types::Symbol::Class(class) => {
                    add(&class.generic_params);
                    for m in class.static_methods.iter().chain(&class.instance_methods) {
                        add(&m.generic_params);
                    }
                }
                baml_sdkgen_types::Symbol::Interface(iface) => {
                    add(&iface.generic_params);
                    for m in &iface.methods {
                        add(&m.function.generic_params);
                    }
                }
                _ => {}
            }
        }
        for (name, symbol) in pool {
            if let baml_sdkgen_types::Symbol::Class(class) = symbol
                && !class.generic_params.is_empty()
            {
                tables.class_params.insert(
                    name.clone(),
                    class
                        .generic_params
                        .iter()
                        .map(|p| p.as_str().to_string())
                        .collect(),
                );
            }
            match symbol {
                baml_sdkgen_types::Symbol::Class(class)
                    if class.crossing == ClassCrossing::Fields =>
                {
                    tables
                        .class_fields
                        .insert(name.clone(), class.properties.clone());
                }
                baml_sdkgen_types::Symbol::Class(class)
                    if class.crossing == ClassCrossing::Opaque =>
                {
                    tables.opaque.insert(name.clone());
                }
                baml_sdkgen_types::Symbol::Enum(enum_) => {
                    tables.enum_variants.insert(
                        name.clone(),
                        enum_.variants.iter().map(|v| v.name.to_string()).collect(),
                    );
                }
                baml_sdkgen_types::Symbol::Interface(iface) => {
                    if !iface.generic_params.is_empty() {
                        tables.class_params.insert(
                            name.clone(),
                            iface
                                .generic_params
                                .iter()
                                .map(|p| p.as_str().to_string())
                                .collect(),
                        );
                    }
                    tables
                        .interface_fields
                        .insert(name.clone(), iface.fields.clone());
                }
                _ => {}
            }
        }
        for name in names {
            tables.type_index.insert(name.clone(), tables.types.len());
            tables.types.push(library_name(name));
            tables.type_names.push(name.clone());
        }
        tables
    }

    pub(crate) fn type_index_of(&self, name: &Name) -> usize {
        self.type_number(name)
    }

    fn type_number(&self, name: &Name) -> usize {
        *self
            .type_index
            .get(name)
            .unwrap_or_else(|| panic!("native back end: `{name}` has no type number"))
    }

    /// The type parameters of class `name` (empty when it is not generic).
    pub(crate) fn class_params(&self, name: &Name) -> &[String] {
        self.class_params.get(name).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn enum_variants(&self, name: &Name) -> &[String] {
        self.enum_variants.get(name).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn add_function(&self, name: String, shape: String, local: bool) -> usize {
        let mut functions = self.functions.borrow_mut();
        if let Some(pos) = functions
            .iter()
            .position(|(n, s, l)| *n == name && *s == shape && *l == local)
        {
            return pos;
        }
        functions.push((name, shape, local));
        functions.len() - 1
    }
}

/// `baml.errors.HostCallable`: the runtime's own type, not generated.
pub(crate) fn is_host_callable(name: &Name) -> bool {
    name.to_string() == "baml.errors.HostCallable"
}

/// Whether a class crosses as a handle on the native back end: an opaque
/// class (a `rust class`) only.
pub(crate) fn native_opaque(name: &Name, analysis: &Analysis) -> bool {
    !is_host_callable(name) && analysis.native.opaque.contains(name)
}

/// The name the library reports for a function, class or enum: the
/// qualified name without the root package (`ns.Name`), and with the
/// package for any other (`baml.time.Duration`).
pub(crate) fn library_name(name: &Name) -> String {
    baml_sdkgen_types::describe_name(name)
}

fn unsupported(reason: impl Into<String>) -> Unsupported {
    Unsupported {
        reason: format!("native back end: {}", reason.into()),
    }
}

thread_local! {
    /// The recursive aliases being expanded: the library describes an
    /// alias's references to itself, inside its own expansion, as `unknown`.
    static SELF_ALIASES: RefCell<Vec<Name>> = const { RefCell::new(Vec::new()) };
}

fn expanding<T>(name: &Name, f: impl FnOnce() -> T) -> T {
    SELF_ALIASES.with(|aliases| aliases.borrow_mut().push(name.clone()));
    let out = f();
    SELF_ALIASES.with(|aliases| aliases.borrow_mut().pop());
    out
}

fn is_expanding(name: &Name) -> bool {
    SELF_ALIASES.with(|aliases| aliases.borrow().contains(name))
}

fn reaches_other_recursive(name: &Name, analysis: &Analysis) -> bool {
    let Some(body) = analysis.recursive_body(name) else {
        return false;
    };
    let mut found = false;
    baml_sdkgen_types::visit_type(body, &mut |ty| {
        if let Ty::TypeAlias(other) = ty
            && other != name
            && analysis.is_recursive_alias(other)
        {
            found = true;
        }
    });
    found
}

/// Resolve aliases (but not `json`) to the type they stand for.
fn resolve<'a>(ty: &'a Ty, analysis: &'a Analysis) -> &'a Ty {
    let mut ty = ty;
    let mut steps = 0;
    while let Ty::TypeAlias(name) = ty {
        match analysis.alias_body(name) {
            Some(body) if steps < 64 => {
                ty = body;
                steps += 1;
            }
            _ => break,
        }
    }
    ty
}

fn is_json(ty: &Ty, analysis: &Analysis) -> bool {
    matches!(resolve(ty, analysis), Ty::TypeAlias(name) if translate_ty::is_canonical_json(name))
}

const JSON_SHAPE: &str = "<bool|int|float|string|bigint|unknown[]|map<string,unknown>>?";

/// Whether a type can cross on the native back end.
pub(crate) fn check(ty: &Ty, analysis: &Analysis) -> Result<(), Unsupported> {
    check_in(ty, analysis, &mut std::collections::HashSet::new())
}

fn check_in(
    ty: &Ty,
    analysis: &Analysis,
    seen: &mut std::collections::HashSet<Name>,
) -> Result<(), Unsupported> {
    match resolve(ty, analysis) {
        Ty::Int
        | Ty::Float
        | Ty::Bool
        | Ty::String
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Bigint
        | Ty::Literal(..)
        | Ty::Unknown
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Enum(_)
        | Ty::EnumVariant(..) => Ok(()),
        Ty::List(inner) => check_in(inner, analysis, seen),
        Ty::Map { key, value } => {
            check_in(key, analysis, seen)?;
            check_in(value, analysis, seen)
        }
        Ty::Union(items) => {
            let (arms, _) = unions::strip_null(items);
            if arms.len() > 1 && arms.iter().any(|t| is_json(t, analysis)) {
                return Err(unsupported(
                    "a union with a `json` member and other members (the library flattens \
                     `json`'s own members into it)",
                ));
            }
            items.iter().try_for_each(|t| check_in(t, analysis, seen))
        }
        Ty::Tuple(items) => items.iter().try_for_each(|t| check_in(t, analysis, seen)),
        Ty::Class(name, args) => {
            for arg in args {
                check_in(arg, analysis, seen)?;
            }
            if is_host_callable(name) || analysis.crossing(name) == Some(ClassCrossing::HostValue) {
                return Ok(());
            }
            match analysis.crossing(name) {
                Some(ClassCrossing::Fields | ClassCrossing::Opaque) | None => {}
                Some(other) => {
                    return Err(unsupported(format!(
                        "`{name}` crosses as {other:?}, which the library cannot carry yet"
                    )));
                }
            }
            if !analysis.is_emitted(name) {
                return Err(unsupported(format!("`{name}` is skipped")));
            }
            if native_opaque(name, analysis) {
                return Ok(());
            }
            if seen.insert(name.clone())
                && let Some(fields) = analysis.native.class_fields.get(name)
            {
                for field in fields {
                    check_in(&field.ty, analysis, seen).map_err(|u| Unsupported {
                        reason: format!("field `{}` of `{name}`: {}", field.name, u.reason),
                    })?;
                }
            }
            Ok(())
        }
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => Ok(()),
        Ty::TypeAlias(name) if !analysis.is_emitted(name) => {
            Err(unsupported(format!("references skipped type `{name}`")))
        }
        Ty::TypeAlias(name) if analysis.is_recursive_alias(name) => {
            if reaches_other_recursive(name, analysis) {
                return Err(unsupported(format!(
                    "recursive alias `{name}` reaches another recursive alias (the library \
                     describes such a cycle differently at each alias)"
                )));
            }
            match analysis.recursive_body(name) {
                Some(body) if seen.insert(name.clone()) => check_in(body, analysis, seen),
                _ => Ok(()),
            }
        }
        Ty::TypeAlias(name) => Err(unsupported(format!("recursive alias `{name}`"))),
        Ty::Media(kind) => Err(unsupported(format!(
            "media ({kind}) does not compile natively yet"
        ))),
        Ty::Function { .. } => exact_function(ty, false, analysis).map_err(unsupported),
        Ty::Future(val, throws) => {
            check_in(val, analysis, seen)?;
            if !matches!(throws.as_ref(), Ty::Never) {
                check_in(throws, analysis, seen)?;
            }
            Ok(())
        }
        Ty::Interface(name, args, assoc) => {
            if !analysis.is_emitted(name) {
                return Err(unsupported(format!(
                    "skipped or unknown interface `{name}`"
                )));
            }
            for a in args {
                check_in(a, analysis, seen)?;
            }
            for (_, a) in assoc {
                check_in(a, analysis, seen)?;
            }
            Ok(())
        }
        Ty::TypeVar(_) => Ok(()),
        Ty::Type | Ty::Resource | Ty::PromptAst | Ty::Never => {
            Err(unsupported(format!("`{ty}` needs a handle")))
        }
    }
}

// ───────────── shapes ─────────────

thread_local! {
    static SHAPE_PARAMS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn with_shape_params<R>(params: &[String], f: impl FnOnce() -> R) -> R {
    let saved = SHAPE_PARAMS.with(|p| std::mem::replace(&mut *p.borrow_mut(), params.to_vec()));
    let out = f();
    SHAPE_PARAMS.with(|p| *p.borrow_mut() = saved);
    out
}

pub(crate) fn function_shape(
    params: &[(&str, &Ty, bool)],
    ret: &Ty,
    type_params: &[String],
    analysis: &Analysis,
) -> String {
    with_shape_params(type_params, || function_shape_in(params, ret, analysis))
}

fn function_shape_in(params: &[(&str, &Ty, bool)], ret: &Ty, analysis: &Analysis) -> String {
    let mut out = String::from("(");
    for (i, (name, ty, has_default)) in params.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if *has_default {
            out.push('?');
        }
        let _ = write!(out, "{name}:");
        write_shape(&mut out, ty, analysis);
    }
    out.push_str(")->");
    write_shape(&mut out, ret, analysis);
    out
}

pub(crate) fn type_shape(name: &Name, analysis: &Analysis) -> String {
    with_shape_params(analysis.native.class_params(name), || {
        type_shape_in(name, analysis)
    })
}

fn type_shape_in(name: &Name, analysis: &Analysis) -> String {
    let mut out = String::new();
    if native_opaque(name, analysis) {
        out.push_str("!opaque");
    } else if let Some(fields) = analysis.native.class_fields.get(name) {
        out.push('{');
        for (i, field) in fields.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(out, "{}:", field.name);
            write_shape(&mut out, &field.ty, analysis);
        }
        out.push('}');
    } else if let Some(fields) = analysis.native.interface_fields.get(name) {
        out.push_str("interface{");
        for (i, field) in fields.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(out, "{}:", field.name);
            write_shape(&mut out, &field.ty, analysis);
        }
        out.push('}');
    } else if let Some(variants) = analysis.native.enum_variants.get(name) {
        let _ = write!(out, "#({})", variants.join(","));
    }
    out
}

fn literal_shape(lit: &baml_base::Literal) -> String {
    match lit {
        baml_base::Literal::String(s) => format!("{:?}", s.as_str()),
        baml_base::Literal::Int(i) => i.to_string(),
        baml_base::Literal::Bool(b) => b.to_string(),
        baml_base::Literal::Float(f) => f
            .parse::<f64>()
            .map_or_else(|_| f.clone(), |f| f.to_string()),
        baml_base::Literal::Bigint(b) => format!("{b}n"),
    }
}

pub(crate) fn flat_arms<'a>(items: &'a [Ty], analysis: &'a Analysis) -> Vec<&'a Ty> {
    fn walk<'a>(items: &'a [Ty], analysis: &'a Analysis, out: &mut Vec<(&'a Ty, String)>) {
        for item in items {
            if matches!(item, Ty::Null) {
                continue;
            }
            match resolve(item, analysis) {
                Ty::Union(inner) => walk(inner, analysis, out),
                _ => {
                    let key = member_key(item, analysis);
                    if !out.iter().any(|(_, k)| *k == key) {
                        out.push((item, key));
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(items, analysis, &mut out);
    let mut members: Vec<&Ty> = out.into_iter().map(|(ty, _)| ty).collect();
    canonical_sort(&mut members, |ty| *ty, analysis);
    members
}

fn canonical_sort<'t, T>(members: &mut [T], ty_of: impl Fn(&T) -> &'t Ty, analysis: &Analysis) {
    let namer = analysis.union_namer();
    let stack: Vec<Name> = SELF_ALIASES.with(|aliases| aliases.borrow().clone());
    members.sort_by_cached_key(|member| {
        namer.describe(&namer.canonical(ty_of(member)), &mut stack.clone())
    });
}

fn member_key(ty: &Ty, analysis: &Analysis) -> String {
    let mut out = String::new();
    write_shape(&mut out, ty, analysis);
    out
}

pub(crate) fn union_has_null(items: &[Ty], analysis: &Analysis) -> bool {
    items.iter().any(|item| match resolve(item, analysis) {
        Ty::Null => true,
        Ty::Union(inner) => union_has_null(inner, analysis),
        _ => false,
    })
}

fn write_throws_shape(out: &mut String, throws: &Ty, analysis: &Analysis) {
    match throws {
        Ty::Never => out.push_str("never"),
        Ty::TypeVar(v) if SHAPE_PARAMS.with(|p| p.borrow().iter().any(|n| n == v.as_str())) => {
            write_shape(out, throws, analysis);
        }
        Ty::TypeVar(_) => out.push_str("unknown"),
        other => write_shape(out, other, analysis),
    }
}

fn write_shape(out: &mut String, ty: &Ty, analysis: &Analysis) {
    match resolve(ty, analysis) {
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => out.push_str(JSON_SHAPE),
        Ty::TypeAlias(name) if analysis.is_recursive_alias(name) => {
            if is_expanding(name) {
                out.push_str("unknown");
            } else if let Some(body) = analysis.recursive_body(name) {
                expanding(name, || write_shape(out, body, analysis));
            }
        }
        Ty::Union(items) if matches!(unions::strip_null(items).0.as_slice(), [only] if is_json(only, analysis)) =>
        {
            out.push_str(JSON_SHAPE);
        }
        Ty::Int => out.push_str("int"),
        Ty::Float => out.push_str("float"),
        Ty::Bool => out.push_str("bool"),
        Ty::Null => out.push_str("null"),
        Ty::String => out.push_str("string"),
        Ty::Uint8Array => out.push_str("bytes"),
        Ty::Bigint => out.push_str("bigint"),
        Ty::Literal(lit, ..) => {
            let _ = write!(out, "lit:{}", literal_shape(lit));
        }
        Ty::Unknown => out.push_str("unknown"),
        Ty::Never => out.push_str("never"),
        Ty::Class(name, _) if analysis.crossing(name) == Some(ClassCrossing::HostValue) => {
            out.push_str("hostvalue");
        }
        Ty::Class(name, args) if !args.is_empty() => {
            let _ = write!(out, "@{}<", library_name(name));
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_shape(out, arg, analysis);
            }
            out.push('>');
        }
        Ty::AssociatedTypeProjection { base, member, .. } => {
            let position = match base.as_ref() {
                Ty::TypeVar(v) => {
                    SHAPE_PARAMS.with(|p| p.borrow().iter().position(|n| n == v.as_str()))
                }
                _ => None,
            };
            match position {
                Some(i) => {
                    let _ = write!(out, "${i}.{member}");
                }
                None => out.push_str("unknown"),
            }
        }
        Ty::TypeVar(v) => {
            match SHAPE_PARAMS.with(|p| p.borrow().iter().position(|n| n == v.as_str())) {
                Some(i) => {
                    let _ = write!(out, "${i}");
                }
                None => {
                    let _ = write!(out, "!{}", v.as_str());
                }
            }
        }
        Ty::Interface(name, args, _) => {
            let _ = write!(out, "@{}", library_name(name));
            if !args.is_empty() {
                out.push('<');
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_shape(out, a, analysis);
                }
                out.push('>');
            }
        }
        Ty::Enum(name) | Ty::EnumVariant(name, _) | Ty::Class(name, _) => {
            let _ = write!(out, "@{}", library_name(name));
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            out.push_str("fn(");
            for (i, p) in params.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_shape(out, &p.ty, analysis);
            }
            out.push_str(")->");
            write_shape(out, ret, analysis);
            out.push_str("^{");
            write_throws_shape(out, throws, analysis);
            out.push('}');
        }
        Ty::Future(val, throws) => {
            out.push_str("future(");
            write_shape(out, val, analysis);
            out.push_str(")^{");
            write_throws_shape(out, throws, analysis);
            out.push('}');
        }
        Ty::List(inner) => {
            write_shape(out, inner, analysis);
            out.push_str("[]");
        }
        Ty::Map { key, value } => {
            out.push_str("map<");
            write_shape(out, key, analysis);
            out.push(',');
            write_shape(out, value, analysis);
            out.push('>');
        }
        Ty::Tuple(items) => {
            out.push('(');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_shape(out, item, analysis);
            }
            out.push(')');
        }
        Ty::Union(items) => {
            let had_null = union_has_null(items, analysis);
            let arms = flat_arms(items, analysis);
            match arms.as_slice() {
                [] => out.push_str("null"),
                [only] => write_shape(out, only, analysis),
                arms => {
                    out.push('<');
                    for (i, arm) in arms.iter().enumerate() {
                        if i > 0 {
                            out.push('|');
                        }
                        write_shape(out, arm, analysis);
                    }
                    out.push('>');
                }
            }
            if had_null && !arms.is_empty() {
                out.push('?');
            }
        }
        other => {
            let _ = write!(out, "!{other}");
        }
    }
}

/// An expression building `ty`'s type as `describe` writes it.
pub(crate) fn type_json(ty: &Ty, analysis: &Analysis) -> TokenStream {
    let simple = |kind: &str| quote! { crate::baml_bridge::serde_json::json!({ "kind": #kind }) };
    match resolve(ty, analysis) {
        Ty::Int => simple("int"),
        Ty::Float => simple("float"),
        Ty::Bool => simple("bool"),
        Ty::String => simple("string"),
        Ty::Null => simple("null"),
        Ty::Uint8Array => simple("bytes"),
        Ty::Bigint => simple("bigint"),
        Ty::Unknown => simple("unknown"),
        Ty::Literal(lit, ..) => {
            let value = match lit {
                baml_base::Literal::String(s) => {
                    let s = s.as_str();
                    quote! { crate::baml_bridge::serde_json::json!(#s) }
                }
                baml_base::Literal::Int(i) => quote! { crate::baml_bridge::serde_json::json!(#i) },
                baml_base::Literal::Bool(b) => quote! { crate::baml_bridge::serde_json::json!(#b) },
                baml_base::Literal::Float(f) => {
                    let f = f.parse::<f64>().unwrap_or(0.0);
                    quote! { crate::baml_bridge::serde_json::json!(#f) }
                }
                baml_base::Literal::Bigint(b) => {
                    let b = b.to_string();
                    return quote! {
                        crate::baml_bridge::serde_json::json!({ "kind": "literal", "value": #b, "bigint": true })
                    };
                }
            };
            quote! { crate::baml_bridge::literal_type(#value) }
        }
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => {
            quote! { <crate::baml_bridge::Json as crate::baml_bridge::codec::BamlType>::baml_type() }
        }
        Ty::TypeAlias(name) if analysis.is_recursive_alias(name) => {
            let qn = baml_sdkgen_types::describe_name(name);
            quote! { crate::baml_bridge::serde_json::json!({ "kind": "alias", "qualified_name": #qn }) }
        }
        Ty::TypeVar(v) => {
            let ident = idents::ident(v.as_str());
            quote! { <#ident as crate::baml_bridge::codec::BamlType>::baml_type() }
        }
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } if matches!(base.as_ref(), Ty::TypeVar(_)) && analysis.is_emitted(&interface.name) => {
            let Ty::TypeVar(v) = base.as_ref() else {
                unreachable!("matched a type parameter")
            };
            let ident = idents::ident(v.as_str());
            let interface = translate_ty::type_path(&interface.name, analysis);
            let member = idents::ident(member.as_str());
            quote! { <<#ident as #interface>::#member as crate::baml_bridge::codec::BamlType>::baml_type() }
        }
        Ty::Class(name, _) if analysis.crossing(name) == Some(ClassCrossing::HostValue) => {
            simple("host_value")
        }
        Ty::Class(name, args) => {
            let qualified = library_name(name);
            let args = args.iter().map(|a| type_json(a, analysis));
            quote! { crate::baml_bridge::named_type("class", #qualified, ::std::vec![#(#args),*]) }
        }
        Ty::Interface(name, args, _) => {
            let qualified = library_name(name);
            let args = args.iter().map(|a| type_json(a, analysis));
            quote! { crate::baml_bridge::named_type("interface", #qualified, ::std::vec![#(#args),*]) }
        }
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            let qualified = library_name(name);
            quote! { crate::baml_bridge::named_type("enum", #qualified, ::std::vec![]) }
        }
        Ty::List(inner) => {
            let inner = type_json(inner, analysis);
            quote! { crate::baml_bridge::serde_json::json!({ "kind": "list", "of": #inner }) }
        }
        Ty::Map { key, value } => {
            let (key, value) = (type_json(key, analysis), type_json(value, analysis));
            quote! { crate::baml_bridge::serde_json::json!({ "kind": "map", "key": #key, "value": #value }) }
        }
        Ty::Tuple(items) => {
            let items = items.iter().map(|t| type_json(t, analysis));
            quote! { crate::baml_bridge::serde_json::json!({ "kind": "tuple", "items": [#(#items),*] }) }
        }
        Ty::Union(items) => {
            let members = items.iter().map(|t| type_json(t, analysis));
            quote! { crate::baml_bridge::union_type(::std::vec![#(#members),*]) }
        }
        Ty::Future(val, throws) => {
            let of = type_json(val, analysis);
            let thr = type_json(throws, analysis);
            quote! { crate::baml_bridge::serde_json::json!({ "kind": "future", "of": #of, "throws": #thr }) }
        }
        other => {
            let kind = format!("{other}");
            quote! { crate::baml_bridge::serde_json::json!({ "kind": #kind }) }
        }
    }
}

/// An expression building `ty`'s canonical `crate::baml_bridge::RealizedTy`
/// using `__linked: &crate::baml_bridge::Linked`.
pub(crate) fn realized_ty_expr(ty: &Ty, linked: &TokenStream, analysis: &Analysis) -> TokenStream {
    match resolve(ty, analysis) {
        Ty::Int => quote! { crate::baml_bridge::RealizedTy::Int },
        Ty::Bigint => quote! { crate::baml_bridge::RealizedTy::Bigint },
        Ty::Float => quote! { crate::baml_bridge::RealizedTy::Float },
        Ty::String => quote! { crate::baml_bridge::RealizedTy::String },
        Ty::Bool => quote! { crate::baml_bridge::RealizedTy::Bool },
        Ty::Null => quote! { crate::baml_bridge::RealizedTy::Null },
        Ty::Uint8Array => quote! { crate::baml_bridge::RealizedTy::Uint8Array },
        Ty::Unknown => quote! { crate::baml_bridge::RealizedTy::Unknown },
        Ty::Never => quote! { crate::baml_bridge::RealizedTy::Never },
        Ty::Type => quote! { crate::baml_bridge::RealizedTy::Type },
        Ty::Resource => quote! { crate::baml_bridge::RealizedTy::Resource },
        Ty::PromptAst => quote! { crate::baml_bridge::RealizedTy::PromptAst },
        Ty::Literal(lit, ..) => realized_literal_expr(lit),
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => {
            quote! { <crate::baml_bridge::Json as crate::baml_bridge::codec::BamlType>::realized_ty(#linked) }
        }
        Ty::TypeAlias(name) if analysis.is_recursive_alias(name) => {
            let qn = library_name(name);
            quote! {
                crate::baml_bridge::RealizedTy::TypeAlias(
                    crate::baml_bridge::WireHead::new(0, ::std::option::Option::None, #qn)
                )
            }
        }
        Ty::TypeVar(v) => {
            let ident = idents::ident(v.as_str());
            quote! { <#ident as crate::baml_bridge::codec::BamlType>::realized_ty(#linked) }
        }
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } if matches!(base.as_ref(), Ty::TypeVar(_)) && analysis.is_emitted(&interface.name) => {
            let Ty::TypeVar(v) = base.as_ref() else {
                unreachable!("matched a type parameter")
            };
            let ident = idents::ident(v.as_str());
            let interface = translate_ty::type_path(&interface.name, analysis);
            let member = idents::ident(member.as_str());
            quote! { <<#ident as #interface>::#member as crate::baml_bridge::codec::BamlType>::realized_ty(#linked) }
        }
        Ty::Class(name, _) if is_host_callable(name) => quote! {
            crate::baml_bridge::RealizedTy::Class(
                #linked.wire_head_by_name("baml.errors.HostCallable"),
                ::std::boxed::Box::new([]),
            )
        },
        Ty::Class(name, _) if analysis.crossing(name) == Some(ClassCrossing::HostValue) => quote! {
            crate::baml_bridge::RealizedTy::Class(
                #linked.wire_head_by_name("baml.host.Value"),
                ::std::boxed::Box::new([]),
            )
        },
        Ty::Class(name, args) => {
            let head = if let Some(&idx) = analysis.native.type_index.get(name) {
                quote! { #linked.wire_head(#idx) }
            } else {
                let qn = library_name(name);
                quote! { #linked.wire_head_by_name(#qn) }
            };
            let args = args.iter().map(|a| realized_ty_expr(a, linked, analysis));
            quote! {
                crate::baml_bridge::RealizedTy::Class(#head, ::std::boxed::Box::new([#(#args),*]))
            }
        }
        Ty::Interface(name, args, _) => {
            let head = if let Some(&idx) = analysis.native.type_index.get(name) {
                quote! { #linked.wire_head(#idx) }
            } else {
                let qn = library_name(name);
                quote! { #linked.wire_head_by_name(#qn) }
            };
            let args = args.iter().map(|a| realized_ty_expr(a, linked, analysis));
            quote! {
                crate::baml_bridge::RealizedTy::Interface(
                    #head,
                    ::std::boxed::Box::new([#(#args),*]),
                    ::std::boxed::Box::new([]),
                )
            }
        }
        Ty::Enum(name) => {
            let head = if let Some(&idx) = analysis.native.type_index.get(name) {
                quote! { #linked.wire_head(#idx) }
            } else {
                let qn = library_name(name);
                quote! { #linked.wire_head_by_name(#qn) }
            };
            quote! { crate::baml_bridge::RealizedTy::Enum(#head) }
        }
        Ty::EnumVariant(name, variant) => {
            let head = if let Some(&idx) = analysis.native.type_index.get(name) {
                quote! { #linked.wire_head(#idx) }
            } else {
                let qn = library_name(name);
                quote! { #linked.wire_head_by_name(#qn) }
            };
            let var = variant.as_str();
            quote! {
                crate::baml_bridge::RealizedTy::EnumVariant(#head, ::std::string::String::from(#var))
            }
        }
        Ty::List(inner) => {
            let elem = realized_ty_expr(inner, linked, analysis);
            quote! { crate::baml_bridge::RealizedTy::List(::std::boxed::Box::new(#elem)) }
        }
        Ty::Map { key, value } => {
            let k = realized_ty_expr(key, linked, analysis);
            let v = realized_ty_expr(value, linked, analysis);
            quote! {
                crate::baml_bridge::RealizedTy::Map {
                    key: ::std::boxed::Box::new(#k),
                    value: ::std::boxed::Box::new(#v),
                }
            }
        }
        Ty::Tuple(items) => {
            let elems = items.iter().map(|t| realized_ty_expr(t, linked, analysis));
            quote! { crate::baml_bridge::RealizedTy::Tuple(::std::boxed::Box::new([#(#elems),*])) }
        }
        Ty::Union(items) => {
            let members = items.iter().map(|t| realized_ty_expr(t, linked, analysis));
            quote! {
                crate::baml_bridge::RealizedTy::Union(::std::boxed::Box::new([#(#members),*])).canonicalize()
            }
        }
        Ty::Future(val, throws) => {
            let v = realized_ty_expr(val, linked, analysis);
            let thr = match throws.as_ref() {
                Ty::TypeVar(p) if !analysis.native.type_param_names.contains(p.as_str()) => {
                    quote! { crate::baml_bridge::RealizedTy::Unknown }
                }
                other => realized_ty_expr(other, linked, analysis),
            };
            quote! {
                crate::baml_bridge::RealizedTy::Future(
                    ::std::boxed::Box::new(#v),
                    ::std::boxed::Box::new(#thr),
                )
            }
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            let ps = params.iter().map(|p| {
                let pty = realized_ty_expr(&p.ty, linked, analysis);
                quote! {
                    crate::baml_bridge::FunctionParamTy::required(::std::option::Option::None, #pty)
                }
            });
            let r = realized_ty_expr(ret, linked, analysis);
            let thr = match throws.as_ref() {
                Ty::TypeVar(p) if !analysis.native.type_param_names.contains(p.as_str()) => {
                    quote! { crate::baml_bridge::RealizedTy::Unknown }
                }
                other => realized_ty_expr(other, linked, analysis),
            };
            quote! {
                crate::baml_bridge::RealizedTy::Function {
                    params: ::std::boxed::Box::new([#(#ps),*]),
                    ret: ::std::boxed::Box::new(#r),
                    throws: ::std::boxed::Box::new(#thr),
                }
            }
        }
        _ => quote! { crate::baml_bridge::RealizedTy::Unknown },
    }
}

fn realized_literal_expr(lit: &baml_base::Literal) -> TokenStream {
    let val = match lit {
        baml_base::Literal::Int(i) => quote! { crate::baml_bridge::Literal::Int(#i) },
        baml_base::Literal::Bool(b) => quote! { crate::baml_bridge::Literal::Bool(#b) },
        baml_base::Literal::String(s) => {
            let s = s.as_str();
            quote! { crate::baml_bridge::Literal::String(::std::string::String::from(#s)) }
        }
        baml_base::Literal::Float(f) => {
            let f = f.as_str();
            quote! { crate::baml_bridge::Literal::Float(::std::string::String::from(#f)) }
        }
        baml_base::Literal::Bigint(b) => {
            let s = b.to_string();
            quote! {
                crate::baml_bridge::Literal::Bigint(
                    <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#s).unwrap_or_default()
                )
            }
        }
    };
    quote! {
        crate::baml_bridge::RealizedTy::Literal(#val, crate::baml_bridge::Freshness::Regular)
    }
}

// ───────────── flat Format v7 codecs ─────────────

fn deref(place: &TokenStream) -> TokenStream {
    let mut tokens = place.clone().into_iter();
    match tokens.next() {
        Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == '&' => tokens.collect(),
        _ => quote! { *#place },
    }
}

fn recv(place: &TokenStream) -> TokenStream {
    let tokens: Vec<proc_macro2::TokenTree> = place.clone().into_iter().collect();
    let rest: &[proc_macro2::TokenTree] = match tokens.first() {
        Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == '&' => &tokens[1..],
        _ => &tokens,
    };
    let plain = rest.iter().all(|t| match t {
        proc_macro2::TokenTree::Ident(_) | proc_macro2::TokenTree::Literal(_) => true,
        proc_macro2::TokenTree::Punct(p) => p.as_char() == '.',
        proc_macro2::TokenTree::Group(_) => false,
    });
    let rest: TokenStream = rest.iter().cloned().collect();
    if plain {
        rest
    } else {
        quote! { (#rest) }
    }
}

/// Encodes `place` (`&T`) as one flat Format v7 slot into `__w`.
pub(crate) fn encode_value(ty: &Ty, place: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    encode(ty, place, ctx)
}

pub(crate) fn encode(ty: &Ty, place: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let v = deref(place);
    match resolve(ty, analysis) {
        Ty::Int => quote! { __w.slot_int(#v); },
        Ty::Float => quote! { __w.slot_float(#v); },
        Ty::Bool => quote! { __w.slot_bool(#v); },
        Ty::String => quote! { __w.slot_string(#place); },
        Ty::Uint8Array => quote! { __w.slot_bytes(#place); },
        Ty::Bigint => quote! { __w.slot_bigint(#place); },
        Ty::Null => quote! { let _ = #place; __w.slot_null(); },
        Ty::Literal(lit, ..) => {
            let expected = literal_shape(lit);
            match lit {
                baml_base::Literal::String(s) => {
                    let s = s.as_str();
                    quote! {
                        if ::std::convert::AsRef::<::core::primitive::str>::as_ref(#place) != #s {
                            __w.invalid(#expected);
                        }
                        __w.slot_string(#s);
                    }
                }
                baml_base::Literal::Int(i) => quote! {
                    if #v != #i { __w.invalid(#expected); }
                    __w.slot_int(#i);
                },
                baml_base::Literal::Bool(b) => quote! {
                    if #v != #b { __w.invalid(#expected); }
                    __w.slot_bool(#b);
                },
                baml_base::Literal::Bigint(_) => {
                    let value = literal(lit);
                    quote! {
                        if #v != #value { __w.invalid(#expected); }
                        __w.slot_bigint(#place);
                    }
                }
                baml_base::Literal::Float(s) => match s.parse::<f64>() {
                    Ok(lit_f) => quote! {
                        #[allow(clippy::float_cmp)]
                        if #v != #lit_f { __w.invalid(#expected); }
                        __w.slot_float(#lit_f);
                    },
                    Err(_) => quote! { __w.slot_float(#v); },
                },
            }
        }
        Ty::Unknown => quote! { crate::baml_bridge::encode_dynamic(#place, __w); },
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => {
            quote! { crate::baml_bridge::encode_json(#place, __w); }
        }
        Ty::TypeAlias(name) if analysis.is_recursive_alias(name) => {
            quote! { crate::baml_bridge::codec::Encode::encode(#place, __w); }
        }
        Ty::TypeVar(_) | Ty::AssociatedTypeProjection { .. } => {
            quote! { crate::baml_bridge::codec::Encode::encode(#place, __w); }
        }
        Ty::Function { .. } => {
            let receiver = recv(place);
            quote! { #receiver.encode(__w); }
        }
        Ty::EnumVariant(name, variant) => {
            let path = translate_ty::type_path(name, analysis);
            let variant_ident = idents::ident(analysis.names.variant(name, variant));
            let expected = format!("{}.{variant}", library_name(name));
            quote! {
                if #v != #path::#variant_ident { __w.invalid(#expected); }
                crate::baml_bridge::codec::Encode::encode(#place, __w);
            }
        }
        Ty::Class(..)
        | Ty::Enum(_)
        | Ty::List(_)
        | Ty::Map { .. }
        | Ty::Tuple(_)
        | Ty::Future(..) => {
            quote! { crate::baml_bridge::codec::Encode::encode(#place, __w); }
        }
        Ty::Union(items) => {
            let (arms, had_null) = unions::strip_null(items);
            match (arms.as_slice(), had_null) {
                ([], _) => quote! { let _ = #place; __w.slot_null(); },
                ([only], true) => {
                    let inner = encode(only, &quote! { __some }, ctx);
                    quote! {
                        match #place {
                            ::std::option::Option::Some(__some) => { #inner }
                            ::std::option::Option::None => __w.slot_null(),
                        }
                    }
                }
                ([only], false) => encode(only, place, ctx),
                (_, false) => quote! { crate::baml_bridge::codec::Encode::encode(#place, __w); },
                (_, true) => quote! {
                    match #place {
                        ::std::option::Option::Some(__some) => {
                            crate::baml_bridge::codec::Encode::encode(__some, __w);
                        }
                        ::std::option::Option::None => __w.slot_null(),
                    }
                },
            }
        }
        Ty::Interface(..) => quote! { crate::baml_bridge::codec::Encode::encode(#place, __w); },
        other => panic!("native back end: no encoder for `{other}` (checked before emitting)"),
    }
}

/// Decodes one flat Format v7 slot from `__r` into the Rust value type of `ty`.
pub(crate) fn decode(ty: &Ty, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Int => {
            quote! { <::core::primitive::i64 as crate::baml_bridge::codec::Decode>::decode(__r)? }
        }
        Ty::Float => {
            quote! { <::core::primitive::f64 as crate::baml_bridge::codec::Decode>::decode(__r)? }
        }
        Ty::Bool => {
            quote! { <::core::primitive::bool as crate::baml_bridge::codec::Decode>::decode(__r)? }
        }
        Ty::String => {
            quote! { <::std::string::String as crate::baml_bridge::codec::Decode>::decode(__r)? }
        }
        Ty::Uint8Array => {
            quote! { <::std::vec::Vec<::core::primitive::u8> as crate::baml_bridge::codec::Decode>::decode(__r)? }
        }
        Ty::Bigint => {
            quote! { <crate::baml_bridge::BigInt as crate::baml_bridge::codec::Decode>::decode(__r)? }
        }
        Ty::Null => quote! { <() as crate::baml_bridge::codec::Decode>::decode(__r)? },
        Ty::Literal(lit, ..) => {
            let value = literal(lit);
            let expected = literal_shape(lit);
            match lit {
                baml_base::Literal::String(s) => {
                    let s = s.as_str();
                    quote! {{
                        let __v = <::std::string::String as crate::baml_bridge::codec::Decode>::decode(__r)?;
                        if __v != #s {
                            return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                                expected: #expected,
                                got: "another string",
                            });
                        }
                        __v
                    }}
                }
                baml_base::Literal::Int(i) => quote! {{
                    let __v = <::core::primitive::i64 as crate::baml_bridge::codec::Decode>::decode(__r)?;
                    if __v != #i {
                        return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                            expected: #expected,
                            got: "another int",
                        });
                    }
                    __v
                }},
                baml_base::Literal::Bool(b) => quote! {{
                    let __v = <::core::primitive::bool as crate::baml_bridge::codec::Decode>::decode(__r)?;
                    if __v != #b {
                        return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                            expected: #expected,
                            got: "another bool",
                        });
                    }
                    __v
                }},
                baml_base::Literal::Float(_) => quote! {{
                    let __v = <::core::primitive::f64 as crate::baml_bridge::codec::Decode>::decode(__r)?;
                    if __v.to_bits() != (#value as ::core::primitive::f64).to_bits() {
                        return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                            expected: #expected,
                            got: "another float",
                        });
                    }
                    __v
                }},
                baml_base::Literal::Bigint(_) => quote! {{
                    let __v = <crate::baml_bridge::BigInt as crate::baml_bridge::codec::Decode>::decode(__r)?;
                    if __v != #value {
                        return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                            expected: #expected,
                            got: "another bigint",
                        });
                    }
                    __v
                }},
            }
        }
        Ty::EnumVariant(name, variant) => {
            let path = translate_ty::type_path(name, analysis);
            let variant_ident = idents::ident(analysis.names.variant(name, variant));
            let expected = format!("{}.{variant}", library_name(name));
            quote! {{
                let __value: #path = crate::baml_bridge::codec::Decode::decode(__r)?;
                if __value != #path::#variant_ident {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                        expected: #expected,
                        got: "another variant",
                    });
                }
                __value
            }}
        }
        Ty::Unknown => quote! { crate::baml_bridge::decode_dynamic(__r)? },
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => {
            quote! { crate::baml_bridge::decode_json(__r)? }
        }
        Ty::TypeAlias(name) if analysis.is_recursive_alias(name) => {
            quote! { crate::baml_bridge::codec::Decode::decode(__r)? }
        }
        Ty::TypeVar(_)
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Class(..)
        | Ty::Interface(..)
        | Ty::Enum(_)
        | Ty::List(_)
        | Ty::Map { .. }
        | Ty::Tuple(_)
        | Ty::Future(..) => {
            quote! { crate::baml_bridge::codec::Decode::decode(__r)? }
        }
        Ty::Function { .. } => quote! { crate::baml_bridge::BamlFunction::decode(__r)? },
        Ty::Never => quote! {
            ::core::result::Result::<::core::convert::Infallible, crate::baml_bridge::DecodeError>::Err(
                crate::baml_bridge::DecodeError::WrongType {
                    expected: "never",
                    got: "a return value",
                },
            )?
        },
        Ty::Union(items) => {
            let (arms, had_null) = unions::strip_null(items);
            match (arms.as_slice(), had_null) {
                ([], _) => quote! { <() as crate::baml_bridge::codec::Decode>::decode(__r)? },
                ([only], true) => {
                    let inner = decode(only, ctx);
                    quote! {{
                        let __pos = __r.position();
                        if __r.u8()? == crate::baml_bridge::tag::NULL {
                            ::std::option::Option::None
                        } else {
                            __r.seek(__pos);
                            ::std::option::Option::Some(#inner)
                        }
                    }}
                }
                ([only], false) => decode(only, ctx),
                (_, false) => quote! { crate::baml_bridge::codec::Decode::decode(__r)? },
                (_, true) => quote! {{
                    let __pos = __r.position();
                    if __r.u8()? == crate::baml_bridge::tag::NULL {
                        ::std::option::Option::None
                    } else {
                        __r.seek(__pos);
                        ::std::option::Option::Some(crate::baml_bridge::codec::Decode::decode(__r)?)
                    }
                }},
            }
        }
        other => panic!("native back end: no decoder for `{other}` (checked before emitting)"),
    }
}

fn literal(lit: &baml_base::Literal) -> TokenStream {
    match lit {
        baml_base::Literal::String(s) => {
            let s = s.as_str();
            quote! { ::std::string::String::from(#s) }
        }
        baml_base::Literal::Int(i) => quote! { #i },
        baml_base::Literal::Bool(b) => quote! { #b },
        baml_base::Literal::Float(f) => {
            let f = f.parse::<f64>().unwrap_or(f64::NAN);
            quote! { #f }
        }
        baml_base::Literal::Bigint(b) => {
            let b = b.to_string();
            quote! { <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#b).unwrap_or_default() }
        }
    }
}

/// Decodes a thrown flat Format v7 slot as `Option<T>`.
fn thrown(ty: &Ty, ctx: &TyCtx<'_>) -> Option<TokenStream> {
    let analysis = ctx.analysis;
    let from_dyn = |ty: &Ty| -> Option<TokenStream> {
        let rust = crate::bridge3::ref_ty(ty, ctx).ok()?;
        Some(quote! { <#rust as crate::baml_bridge::codec::FromDynamic>::from_dynamic(__r)? })
    };
    Some(match resolve(ty, analysis) {
        Ty::Int
        | Ty::Float
        | Ty::Bool
        | Ty::String
        | Ty::Uint8Array
        | Ty::Bigint
        | Ty::Null
        | Ty::Unknown
        | Ty::TypeVar(_)
        | Ty::Class(..)
        | Ty::Enum(_)
        | Ty::EnumVariant(..)
        | Ty::List(_)
        | Ty::Map { .. }
        | Ty::Tuple(_)
        | Ty::Future(..)
        | Ty::Function { .. } => return from_dyn(ty),
        Ty::TypeAlias(name)
            if translate_ty::is_canonical_json(name) || analysis.is_recursive_alias(name) =>
        {
            return from_dyn(ty);
        }
        Ty::Literal(lit, ..) => {
            let LiteralCodec { read_is, .. } = literal_codec(lit);
            let value = literal(lit);
            quote! {{
                let __pos = __r.position();
                if #read_is {
                    ::std::option::Option::Some(#value)
                } else {
                    __r.seek(__pos);
                    ::std::option::Option::None
                }
            }}
        }
        Ty::Union(items) => {
            let (arms, had_null) = unions::strip_null(items);
            let nullable = had_null || ctx.unions.flat(items).is_some_and(|flat| flat.nullable);
            if arms.is_empty() {
                return from_dyn(&Ty::Null);
            }
            let inner = match arms.as_slice() {
                [only] => thrown(only, ctx)?,
                arms => {
                    let union_enum = ctx.unions.lookup(ctx.leaf, arms)?;
                    let has_from_dynamic = !union_enum
                        .generic_params
                        .iter()
                        .any(|p| !analysis.native.type_param_names.contains(p));
                    if has_from_dynamic {
                        let path = union_path(union_enum, ctx);
                        quote! { <#path as crate::baml_bridge::codec::FromDynamic>::from_dynamic(__r)? }
                    } else {
                        let expr_path = {
                            let ident = idents::ident(&union_enum.rust_name);
                            let mods = ctx.leaf.iter().map(|seg| idents::ident(seg));
                            let params: Vec<_> = union_enum
                                .generic_params
                                .iter()
                                .map(|p| idents::ident(p))
                                .collect();
                            if params.is_empty() {
                                quote! { crate::#(#mods::)*#ident }
                            } else {
                                quote! { crate::#(#mods::)*#ident::<#(#params),*> }
                            }
                        };
                        let mut trial_indices = union_enum.trial_order.clone();
                        trial_indices.sort_by_key(|&idx| {
                            crate::bridge3::union_trial_priority(
                                &union_enum.arms[idx].kind,
                                analysis,
                            )
                        });
                        let build_try = |idx: usize,
                                         guard: Option<TokenStream>|
                         -> Option<TokenStream> {
                            let arm = &union_enum.arms[idx];
                            let variant = idents::ident(&arm.variant);
                            let body = match &arm.kind {
                                UnionArmKind::Payload(arm_ty) => {
                                    let read = thrown(arm_ty, ctx)?;
                                    quote! {
                                        __r.seek(__start);
                                        if let ::std::option::Option::Some(__v) = #read {
                                            break ::std::option::Option::Some(#expr_path::#variant(__v));
                                        }
                                    }
                                }
                                UnionArmKind::Literal(lit) => {
                                    let LiteralCodec { read_is, .. } = literal_codec(lit);
                                    quote! {
                                        __r.seek(__start);
                                        if #read_is {
                                            break ::std::option::Option::Some(#expr_path::#variant);
                                        }
                                    }
                                }
                            };
                            Some(match guard {
                                Some(g) => quote! { if #g { #body } },
                                None => body,
                            })
                        };
                        let mut handle_indices: Vec<(u8, usize, usize)> = union_enum
                            .trial_order
                            .iter()
                            .enumerate()
                            .filter_map(|(pos, &idx)| {
                                let tier = arm_handle_tier(&union_enum.arms[idx].kind, analysis)?;
                                Some((tier, pos, idx))
                            })
                            .collect();
                        handle_indices.sort_by_key(|&(tier, pos, _)| (tier, pos));
                        let handle_tries: Vec<_> = handle_indices
                            .into_iter()
                            .filter_map(|(_, _, idx)| build_try(idx, None))
                            .collect();
                        let exact_leaf_tries: Vec<_> = trial_indices
                            .iter()
                            .copied()
                            .filter_map(|idx| {
                                let g = arm_exact_leaf_tag_check(&union_enum.arms[idx].kind, ctx)?;
                                build_try(idx, Some(g))
                            })
                            .collect();
                        let fallback_leaf_tries: Vec<_> = trial_indices
                            .iter()
                            .copied()
                            .filter_map(|idx| {
                                let g = arm_widening_or_catchall_leaf_tag_check(
                                    &union_enum.arms[idx].kind,
                                    ctx,
                                )?;
                                build_try(idx, Some(g))
                            })
                            .collect();
                        let path = union_path(union_enum, ctx);
                        quote! {{
                            let __start = __r.position();
                            let __tag = __r.u8()?;
                            #[allow(clippy::never_loop)]
                            loop {
                                if __tag == crate::baml_bridge::tag::REF_HANDLE {
                                    #(#handle_tries)*
                                } else {
                                    #(#exact_leaf_tries)*
                                    #(#fallback_leaf_tries)*
                                }
                                __r.seek(__start);
                                break ::std::option::Option::None::<#path>;
                            }
                        }}
                    }
                }
            };
            if nullable {
                quote! {{
                    let __start = __r.position();
                    if __r.u8()? == crate::baml_bridge::tag::NULL {
                        ::std::option::Option::Some(::std::option::Option::None)
                    } else {
                        __r.seek(__start);
                        (#inner).map(::std::option::Option::Some)
                    }
                }}
            } else {
                inner
            }
        }
        _ => return None,
    })
}

fn union_path(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> TokenStream {
    let ident = idents::ident(&union_enum.rust_name);
    let mods = ctx.leaf.iter().map(|seg| idents::ident(seg));
    let params: Vec<_> = union_enum
        .generic_params
        .iter()
        .map(|p| idents::ident(p))
        .collect();
    if params.is_empty() {
        quote! { crate::#(#mods::)*#ident }
    } else {
        quote! { crate::#(#mods::)*#ident<#(#params),*> }
    }
}

// ───────────── types ─────────────

/// A class that crosses as an opaque handle.
pub(crate) fn opaque_class(
    name: &Name,
    docstring: Option<&str>,
    methods: &[TokenStream],
    analysis: &Analysis,
) -> TokenStream {
    let class_name = analysis.names.type_name(name);
    let ident = idents::ident(class_name);
    let cancel_handle = if name.to_string() == "baml.spawn.CancelToken" {
        quote! {
            impl crate::baml_bridge::CancelHandle for #ident {
                fn cancel_handle(&self) -> &crate::baml_bridge::Handle { &self.0 }
            }
        }
    } else {
        TokenStream::new()
    };
    let qualified = library_name(name);
    let k = analysis.native.type_number(name);
    let note = format!(
        "A `{class_name}` is the library's own object, held by a handle: the \
         library returns one and receives it back as itself. It has no \
         constructor and no readable fields (a `rust class`). Two values are \
         equal exactly when they are one object (the same handle id, from the \
         same load of the library), and they hash by it."
    );
    let docs = crate::emit::function::doc_attrs(Some(&match docstring {
        Some(docstring) => format!("{docstring}\n\n{note}"),
        None => note,
    }));
    let methods_impl = if methods.is_empty() {
        TokenStream::new()
    } else {
        quote! {
            impl #ident {
                #(#methods)*
            }
        }
    };
    quote! {
        #(#docs)*
        #[derive(Clone, PartialEq, Eq, Hash)]
        pub struct #ident(crate::baml_bridge::Handle);

        #methods_impl

        impl ::std::fmt::Debug for #ident {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                formatter.debug_tuple(#class_name).field(&self.0).finish()
            }
        }

        #cancel_handle

        impl crate::baml_bridge::codec::BamlType for #ident {
            fn baml_type() -> crate::baml_bridge::serde_json::Value {
                crate::baml_bridge::named_type("class", #qualified, ::std::vec![])
            }

            fn realized_ty(
                __linked: &crate::baml_bridge::Linked,
            ) -> crate::baml_bridge::RealizedTy {
                crate::baml_bridge::RealizedTy::Class(
                    __linked.wire_head(#k),
                    ::std::boxed::Box::new([]),
                )
            }
        }

        impl crate::baml_bridge::codec::Encode for #ident {
            fn encode(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.slot_handle(&self.0);
            }
        }

        impl crate::baml_bridge::codec::Decode for #ident {
            fn decode(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                if __r.u8()? != crate::baml_bridge::tag::REF_HANDLE {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                        expected: #qualified,
                        got: "another tag",
                    });
                }
                let __id_pos = __r.position();
                let __id = __r.u64()?;
                let _kind = __r.u8()?;
                let __rtid = __r.u32()?;
                let __actual = __r.resolve_handle_ty(__id, __rtid)?;
                if !<Self as crate::baml_bridge::codec::BamlType>::matches_handle_ty(
                    __r.linked(),
                    &__actual,
                ) {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::FqnMismatch {
                        expected: #qualified,
                        got: __actual.to_string(),
                    });
                }
                __r.linked().check_sdk_type_ok(#k)?;
                __r.adopt_handle(__id_pos, __id).map(Self)
            }
        }

        impl crate::baml_bridge::codec::EncodeDynamic for #ident {
            fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.slot_handle(&self.0);
            }
        }

        impl crate::baml_bridge::codec::FromDynamic for #ident {
            fn from_dynamic(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __pos = __r.position();
                if __r.u8()? == crate::baml_bridge::tag::REF_HANDLE {
                    let __id_pos = __r.position();
                    let __id = __r.u64()?;
                    let _kind = __r.u8()?;
                    let __rtid = __r.u32()?;
                    let __actual = __r.resolve_handle_ty(__id, __rtid)?;
                    if <Self as crate::baml_bridge::codec::BamlType>::matches_handle_ty(
                        __r.linked(),
                        &__actual,
                    ) {
                        __r.linked().check_sdk_type_ok(#k)?;
                        return __r.adopt_handle(__id_pos, __id).map(|h| ::std::option::Option::Some(Self(h)));
                    }
                }
                __r.seek(__pos);
                ::std::result::Result::Ok(::std::option::Option::None)
            }

            fn from_resolved_handle(
                __linked: ::std::sync::Arc<crate::baml_bridge::Linked>,
                __handle: crate::baml_bridge::Handle,
                _kind: ::core::primitive::u8,
                _rtid: ::core::primitive::u32,
                _actual: ::std::sync::Arc<crate::baml_bridge::RealizedTy>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                __linked.check_sdk_type_ok(#k)?;
                ::std::result::Result::Ok(Self(__handle))
            }
        }
    }
}

/// Flat Format v7 codec impls of an enum (`tag::ENUM + type_id + variant_idx`).
pub(crate) fn enum_impls(name: &Name, enum_: &Enum, analysis: &Analysis) -> TokenStream {
    let fqn = name.to_string();
    let ident = idents::ident(analysis.names.type_name(name));
    let qualified = library_name(name);
    let k = analysis.native.type_number(name);
    let mut encode_arms = Vec::new();
    let mut decode_arms = Vec::new();
    for (index, variant) in enum_.variants.iter().enumerate() {
        let variant_ident = idents::ident(analysis.names.variant(name, &variant.name));
        let index = u32::try_from(index).expect("enum variant count fits u32");
        encode_arms.push(quote! { Self::#variant_ident => #index });
        decode_arms.push(quote! { #index => ::std::result::Result::Ok(Self::#variant_ident) });
    }
    let encode_body = if encode_arms.is_empty() {
        quote! { match *self {} }
    } else {
        quote! {
            let __id = __w.type_id(#k);
            __w.slot_enum(__id, match self { #(#encode_arms,)* });
        }
    };
    let base = quote! {
        impl crate::baml_bridge::codec::BamlType for #ident {
            fn baml_type() -> crate::baml_bridge::serde_json::Value {
                crate::baml_bridge::named_type("enum", #qualified, ::std::vec![])
            }

            fn realized_ty(
                __linked: &crate::baml_bridge::Linked,
            ) -> crate::baml_bridge::RealizedTy {
                crate::baml_bridge::RealizedTy::Enum(__linked.wire_head(#k))
            }

            fn matches_handle_ty(
                _linked: &crate::baml_bridge::Linked,
                _actual: &crate::baml_bridge::RealizedTy,
            ) -> ::core::primitive::bool {
                false
            }

            fn matches_leaf_tag(__tag: ::core::primitive::u8) -> ::core::primitive::bool {
                __tag == crate::baml_bridge::tag::ENUM
            }
        }

        impl crate::baml_bridge::codec::Encode for #ident {
            #[allow(unused_variables)]
            fn encode(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                #encode_body
            }
        }

        impl crate::baml_bridge::codec::Decode for #ident {
            fn decode(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                if __r.u8()? != crate::baml_bridge::tag::ENUM {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                        expected: #qualified,
                        got: "another tag",
                    });
                }
                let __id = __r.u32()?;
                if !__r.is_type(__id, #k)? {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::FqnMismatch {
                        expected: #qualified,
                        got: __r.type_name(__id).unwrap_or("?").to_string(),
                    });
                }
                match __r.u32()? {
                    #(#decode_arms,)*
                    __index => ::std::result::Result::Err(crate::baml_bridge::DecodeError::UnknownEnumVariant {
                        enum_fqn: #fqn,
                        got: ::std::format!("#{__index}"),
                    }),
                }
            }
        }

        impl crate::baml_bridge::codec::EncodeDynamic for #ident {
            fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                <Self as crate::baml_bridge::codec::Encode>::encode(self, __w);
            }
        }

        impl crate::baml_bridge::codec::FromDynamic for #ident {
            fn from_dynamic(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __pos = __r.position();
                if __r.u8()? == crate::baml_bridge::tag::ENUM {
                    let __id = __r.u32()?;
                    if __r.is_type(__id, #k)? {
                        return match __r.u32()? {
                            #(#decode_arms,)*
                            __index => ::std::result::Result::Err(crate::baml_bridge::DecodeError::UnknownEnumVariant {
                                enum_fqn: #fqn,
                                got: ::std::format!("#{__index}"),
                            }),
                        }
                        .map(::std::option::Option::Some);
                    }
                }
                __r.seek(__pos);
                ::std::result::Result::Ok(::std::option::Option::None)
            }
        }
    };
    let ref_impls = crate::bridge3::emit_enum_ref_impls(name, enum_, analysis);
    quote! { #base #ref_impls }
}

/// Flat Format v7 codec impls of a synthesized union enum (works uniformly for
/// concrete, generic, nullable, and recursive unions with zero member-index
/// machinery).
pub(crate) fn union_impls(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> TokenStream {
    match &union_enum.recursive_alias {
        Some(alias) => expanding(alias, || union_impls_of(union_enum, ctx)),
        None => union_impls_of(union_enum, ctx),
    }
}

fn arm_handle_tier(kind: &UnionArmKind, analysis: &Analysis) -> Option<u8> {
    match kind {
        UnionArmKind::Literal(_) => None,
        UnionArmKind::Payload(ty) => match resolve(ty, analysis) {
            Ty::Int
            | Ty::Float
            | Ty::Bool
            | Ty::Null
            | Ty::String
            | Ty::Uint8Array
            | Ty::Bigint
            | Ty::Literal(..)
            | Ty::Enum(_)
            | Ty::EnumVariant(..) => None,
            Ty::Class(n, _) if analysis.crossing(n) == Some(ClassCrossing::HostValue) => None,
            Ty::Class(..)
            | Ty::List(_)
            | Ty::Map { .. }
            | Ty::Tuple(_)
            | Ty::Future(..)
            | Ty::Function { .. }
            | Ty::Union(_) => Some(0),
            Ty::Interface(..) => Some(1),
            Ty::TypeAlias(n) if translate_ty::is_canonical_json(n) => Some(3),
            Ty::TypeAlias(n) if analysis.is_recursive_alias(n) => Some(0),
            Ty::TypeVar(_) | Ty::AssociatedTypeProjection { .. } => Some(2),
            Ty::Unknown => Some(4),
            _ => None,
        },
    }
}

fn arm_is_generic_or_nested_leaf(kind: &UnionArmKind, analysis: &Analysis) -> bool {
    match kind {
        UnionArmKind::Literal(_) => false,
        UnionArmKind::Payload(ty) => match resolve(ty, analysis) {
            Ty::TypeVar(_) | Ty::AssociatedTypeProjection { .. } | Ty::Union(_) => true,
            Ty::TypeAlias(n)
                if !translate_ty::is_canonical_json(n) && analysis.is_recursive_alias(n) =>
            {
                true
            }
            _ => false,
        },
    }
}

fn arm_leaf_tag_check(kind: &UnionArmKind, ctx: &TyCtx<'_>) -> Option<TokenStream> {
    let analysis = ctx.analysis;
    match kind {
        UnionArmKind::Literal(lit) => Some(literal_leaf_tag_check(lit)),
        UnionArmKind::Payload(ty) => match resolve(ty, analysis) {
            Ty::Literal(lit, ..) => Some(literal_leaf_tag_check(lit)),
            Ty::Enum(_) | Ty::EnumVariant(..) => {
                Some(quote! { __tag == crate::baml_bridge::tag::ENUM })
            }
            Ty::Int => Some(quote! { __tag == crate::baml_bridge::tag::INT }),
            Ty::Float => Some(
                quote! { __tag == crate::baml_bridge::tag::FLOAT || __tag == crate::baml_bridge::tag::INT },
            ),
            Ty::Bool => Some(quote! { __tag == crate::baml_bridge::tag::BOOL }),
            Ty::Null => Some(quote! { __tag == crate::baml_bridge::tag::NULL }),
            Ty::String => Some(quote! { __tag == crate::baml_bridge::tag::STRING }),
            Ty::Uint8Array => Some(quote! { __tag == crate::baml_bridge::tag::BYTES }),
            Ty::Bigint => Some(
                quote! { __tag == crate::baml_bridge::tag::BIGINT || __tag == crate::baml_bridge::tag::INT },
            ),
            Ty::Class(n, _) if analysis.crossing(n) == Some(ClassCrossing::HostValue) => {
                Some(quote! { __tag == crate::baml_bridge::tag::HOST_VALUE })
            }
            Ty::Class(..)
            | Ty::List(_)
            | Ty::Map { .. }
            | Ty::Tuple(_)
            | Ty::Future(..)
            | Ty::Function { .. } => None,
            _ => {
                let rty = crate::bridge3::ref_ty(ty, ctx).ok()?;
                Some(
                    quote! { <#rty as crate::baml_bridge::codec::BamlType>::matches_leaf_tag(__tag) },
                )
            }
        },
    }
}

fn literal_leaf_tag_check(lit: &baml_base::Literal) -> TokenStream {
    match lit {
        baml_base::Literal::String(_) => quote! { __tag == crate::baml_bridge::tag::STRING },
        baml_base::Literal::Int(_) => quote! { __tag == crate::baml_bridge::tag::INT },
        baml_base::Literal::Float(_) => quote! { __tag == crate::baml_bridge::tag::FLOAT },
        baml_base::Literal::Bool(_) => quote! { __tag == crate::baml_bridge::tag::BOOL },
        baml_base::Literal::Bigint(_) => {
            quote! { __tag == crate::baml_bridge::tag::BIGINT || __tag == crate::baml_bridge::tag::INT }
        }
    }
}

fn literal_exact_leaf_tag_check(lit: &baml_base::Literal) -> TokenStream {
    match lit {
        baml_base::Literal::String(_) => quote! { __tag == crate::baml_bridge::tag::STRING },
        baml_base::Literal::Int(_) => quote! { __tag == crate::baml_bridge::tag::INT },
        baml_base::Literal::Float(_) => quote! { __tag == crate::baml_bridge::tag::FLOAT },
        baml_base::Literal::Bool(_) => quote! { __tag == crate::baml_bridge::tag::BOOL },
        baml_base::Literal::Bigint(_) => quote! { __tag == crate::baml_bridge::tag::BIGINT },
    }
}

fn arm_exact_leaf_tag_check(kind: &UnionArmKind, ctx: &TyCtx<'_>) -> Option<TokenStream> {
    let analysis = ctx.analysis;
    match kind {
        UnionArmKind::Literal(lit) => Some(literal_exact_leaf_tag_check(lit)),
        UnionArmKind::Payload(ty) => match resolve(ty, analysis) {
            Ty::Literal(lit, ..) => Some(literal_exact_leaf_tag_check(lit)),
            Ty::Enum(_) | Ty::EnumVariant(..) => {
                Some(quote! { __tag == crate::baml_bridge::tag::ENUM })
            }
            Ty::Int => Some(quote! { __tag == crate::baml_bridge::tag::INT }),
            Ty::Float => Some(quote! { __tag == crate::baml_bridge::tag::FLOAT }),
            Ty::Bool => Some(quote! { __tag == crate::baml_bridge::tag::BOOL }),
            Ty::Null => Some(quote! { __tag == crate::baml_bridge::tag::NULL }),
            Ty::String => Some(quote! { __tag == crate::baml_bridge::tag::STRING }),
            Ty::Uint8Array => Some(quote! { __tag == crate::baml_bridge::tag::BYTES }),
            Ty::Bigint => Some(quote! { __tag == crate::baml_bridge::tag::BIGINT }),
            Ty::Class(n, _) if analysis.crossing(n) == Some(ClassCrossing::HostValue) => {
                Some(quote! { __tag == crate::baml_bridge::tag::HOST_VALUE })
            }
            Ty::Unknown => None,
            Ty::TypeAlias(n) if translate_ty::is_canonical_json(n) => None,
            Ty::Class(..)
            | Ty::List(_)
            | Ty::Map { .. }
            | Ty::Tuple(_)
            | Ty::Future(..)
            | Ty::Function { .. } => None,
            _ => {
                let rty = crate::bridge3::ref_ty(ty, ctx).ok()?;
                Some(
                    quote! { <#rty as crate::baml_bridge::codec::BamlType>::matches_exact_leaf_tag(__tag) },
                )
            }
        },
    }
}

fn arm_widening_or_catchall_leaf_tag_check(
    kind: &UnionArmKind,
    ctx: &TyCtx<'_>,
) -> Option<TokenStream> {
    let analysis = ctx.analysis;
    match kind {
        UnionArmKind::Literal(baml_base::Literal::Bigint(_)) => {
            Some(quote! { __tag == crate::baml_bridge::tag::INT })
        }
        UnionArmKind::Literal(_) => None,
        UnionArmKind::Payload(ty) => match resolve(ty, analysis) {
            Ty::Literal(baml_base::Literal::Bigint(_), ..) | Ty::Float | Ty::Bigint => {
                Some(quote! { __tag == crate::baml_bridge::tag::INT })
            }
            Ty::Unknown => Some(quote! { true }),
            Ty::TypeAlias(n) if translate_ty::is_canonical_json(n) => Some(quote! {
                <crate::baml_bridge::serde_json::Value as crate::baml_bridge::codec::BamlType>::matches_leaf_tag(__tag)
            }),
            Ty::Literal(..)
            | Ty::Enum(_)
            | Ty::EnumVariant(..)
            | Ty::Int
            | Ty::Bool
            | Ty::Null
            | Ty::String
            | Ty::Uint8Array
            | Ty::Class(..)
            | Ty::List(_)
            | Ty::Map { .. }
            | Ty::Tuple(_)
            | Ty::Future(..)
            | Ty::Function { .. } => None,
            _ => {
                let rty = crate::bridge3::ref_ty(ty, ctx).ok()?;
                Some(quote! {
                    !<#rty as crate::baml_bridge::codec::BamlType>::matches_exact_leaf_tag(__tag)
                        && <#rty as crate::baml_bridge::codec::BamlType>::matches_leaf_tag(__tag)
                })
            }
        },
    }
}

fn union_impls_of(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let as_ty = Ty::Union(
        union_enum
            .arms
            .iter()
            .filter_map(|arm| match &arm.kind {
                UnionArmKind::Payload(ty) => Some(ty.clone()),
                UnionArmKind::Literal(_) => None,
            })
            .collect::<Vec<_>>()
            .into(),
    );
    if check(&as_ty, analysis).is_err() {
        return TokenStream::new();
    }
    if union_enum
        .generic_params
        .iter()
        .any(|p| !analysis.native.type_param_names.contains(p))
    {
        return TokenStream::new();
    }
    let ident = idents::ident(&union_enum.rust_name);
    let name = union_enum.rust_name.as_str();
    let params: Vec<proc_macro2::Ident> = union_enum
        .generic_params
        .iter()
        .map(|p| idents::ident(p))
        .collect();
    let (impl_generics, ty_generics) = if params.is_empty() {
        (TokenStream::new(), TokenStream::new())
    } else {
        (
            quote! { <#(#params: crate::baml_bridge::BamlValue),*> },
            quote! { <#(#params),*> },
        )
    };
    let linked_ident = quote! { __linked };
    let member_types: Vec<TokenStream> = union_enum
        .arms
        .iter()
        .map(|arm| match &arm.kind {
            UnionArmKind::Payload(ty) => type_json(ty, analysis),
            UnionArmKind::Literal(literal) => literal_codec(literal).type_json,
        })
        .collect();
    let member_realized_types: Vec<TokenStream> = union_enum
        .arms
        .iter()
        .map(|arm| match &arm.kind {
            UnionArmKind::Payload(ty) => realized_ty_expr(ty, &linked_ident, analysis),
            UnionArmKind::Literal(lit) => realized_literal_expr(lit),
        })
        .collect();
    let written_member_types: Vec<&TokenStream> = union_enum
        .trial_order
        .iter()
        .filter_map(|&index| member_types.get(index))
        .collect();
    let written_member_realized_types: Vec<&TokenStream> = union_enum
        .trial_order
        .iter()
        .filter_map(|&index| member_realized_types.get(index))
        .collect();

    let mut encode_arms = Vec::new();
    for arm in &union_enum.arms {
        let variant = idents::ident(&arm.variant);
        match &arm.kind {
            UnionArmKind::Payload(ty) => {
                let enc = encode(ty, &quote! { __value }, ctx);
                encode_arms.push(quote! { Self::#variant(__value) => { #enc } });
            }
            UnionArmKind::Literal(lit) => {
                let LiteralCodec { write_slot, .. } = literal_codec(lit);
                encode_arms.push(quote! { Self::#variant => { #write_slot } });
            }
        }
    }

    // Handle-capable arms in deterministic priority order:
    // tier 0 (specific concrete handles/classes/containers/futures/fns/recursive aliases),
    // tier 1 (TypeVar / AssociatedTypeProjection),
    // tier 2 (Json),
    // tier 3 (Value / unknown).
    let mut handle_arm_indices: Vec<(u8, usize, usize)> = union_enum
        .trial_order
        .iter()
        .enumerate()
        .filter_map(|(pos, &idx)| {
            let tier = arm_handle_tier(&union_enum.arms[idx].kind, analysis)?;
            Some((tier, pos, idx))
        })
        .collect();
    handle_arm_indices.sort_by_key(|&(tier, pos, _)| (tier, pos));

    let mut handle_match_checks = Vec::new();
    let mut handle_adopt_arms = Vec::new();
    let mut handle_resolved_arms = Vec::new();
    for &(_, _, idx) in &handle_arm_indices {
        let arm = &union_enum.arms[idx];
        let variant = idents::ident(&arm.variant);
        if let UnionArmKind::Payload(ty) = &arm.kind
            && let Ok(arm_rty) = crate::bridge3::ref_ty(ty, ctx)
        {
            handle_match_checks.push(quote! {
                <#arm_rty as crate::baml_bridge::codec::BamlType>::matches_handle_ty(
                    __linked,
                    __actual,
                )
            });
            handle_adopt_arms.push(quote! {
                if <#arm_rty as crate::baml_bridge::codec::BamlType>::matches_handle_id(
                    __r.linked(),
                    __hid,
                    ::std::option::Option::Some(__rtid),
                    &__actual,
                ) {
                    let __raw = __r.adopt_handle(__id_pos, __hid)?;
                    return <#arm_rty as crate::baml_bridge::codec::FromDynamic>::from_resolved_handle(
                        __r.linked_arc(),
                        __raw,
                        __kind,
                        __rtid,
                        __actual,
                    )
                    .map(Self::#variant)
                    .map(::std::option::Option::Some);
                }
            });
            handle_resolved_arms.push(quote! {
                if <#arm_rty as crate::baml_bridge::codec::BamlType>::matches_handle_id(
                    &__linked,
                    __handle.id(),
                    ::std::option::Option::Some(__rtid),
                    &__actual,
                ) {
                    return <#arm_rty as crate::baml_bridge::codec::FromDynamic>::from_resolved_handle(
                        __linked,
                        __handle,
                        __kind,
                        __rtid,
                        __actual,
                    )
                    .map(Self::#variant);
                }
            });
        }
    }

    let mut leaf_tag_checks = Vec::new();
    let mut seen_leaf_checks = std::collections::HashSet::new();
    let mut exact_leaf_tag_checks = Vec::new();
    let mut seen_exact_leaf_checks = std::collections::HashSet::new();
    for &idx in &union_enum.trial_order {
        if let Some(check) = arm_leaf_tag_check(&union_enum.arms[idx].kind, ctx)
            && seen_leaf_checks.insert(check.to_string())
        {
            leaf_tag_checks.push(check);
        }
        if let Some(check) = arm_exact_leaf_tag_check(&union_enum.arms[idx].kind, ctx)
            && seen_exact_leaf_checks.insert(check.to_string())
        {
            exact_leaf_tag_checks.push(check);
        }
    }

    let has_generic_leaf = union_enum
        .arms
        .iter()
        .any(|arm| arm_is_generic_or_nested_leaf(&arm.kind, analysis));

    let ref_handle_match_arm = if handle_adopt_arms.is_empty() {
        TokenStream::new()
    } else {
        quote! {
            crate::baml_bridge::tag::REF_HANDLE => {
                let __id_pos = __r.position();
                let __hid = __r.u64()?;
                let __kind = __r.u8()?;
                let __rtid = __r.u32()?;
                let __actual = __r.resolve_handle_ty(__hid, __rtid)?;
                #(#handle_adopt_arms)*
            }
        }
    };

    let from_dynamic_dispatch = if !has_generic_leaf {
        emit_concrete_union_tag_dispatch(union_enum, ctx, &ref_handle_match_arm)
    } else {
        emit_generic_union_tag_dispatch(union_enum, ctx, &ref_handle_match_arm)
    };

    let baml_type_body = if let Some(alias) = &union_enum.recursive_alias {
        let qn = baml_sdkgen_types::describe_name(alias);
        quote! { crate::baml_bridge::serde_json::json!({ "kind": "alias", "qualified_name": #qn }) }
    } else {
        quote! { crate::baml_bridge::union_type(::std::vec![#(#written_member_types),*]) }
    };

    let realized_ty_body = if let Some(alias) = &union_enum.recursive_alias {
        let qn = library_name(alias);
        quote! {
            crate::baml_bridge::RealizedTy::TypeAlias(
                crate::baml_bridge::WireHead::new(0, ::std::option::Option::None, #qn)
            )
        }
    } else {
        quote! {
            crate::baml_bridge::RealizedTy::Union(
                ::std::boxed::Box::new([#(#written_member_realized_types),*]),
            )
            .canonicalize()
        }
    };

    let matches_handle_body = if handle_match_checks.is_empty() {
        quote! { false }
    } else {
        quote! { #(#handle_match_checks)||* }
    };

    let matches_leaf_body = if leaf_tag_checks.is_empty() {
        quote! { false }
    } else {
        quote! { #(#leaf_tag_checks)||* }
    };

    let matches_exact_leaf_body = if exact_leaf_tag_checks.is_empty() {
        quote! { false }
    } else {
        quote! { #(#exact_leaf_tag_checks)||* }
    };

    quote! {
        impl #impl_generics crate::baml_bridge::codec::BamlType for #ident #ty_generics {
            fn baml_type() -> crate::baml_bridge::serde_json::Value {
                #baml_type_body
            }

            #[allow(unused_variables)]
            fn realized_ty(
                __linked: &crate::baml_bridge::Linked,
            ) -> crate::baml_bridge::RealizedTy {
                #realized_ty_body
            }

            #[allow(unused_variables)]
            fn matches_handle_ty(
                __linked: &crate::baml_bridge::Linked,
                __actual: &crate::baml_bridge::RealizedTy,
            ) -> ::core::primitive::bool {
                #matches_handle_body
            }

            #[allow(unused_variables)]
            fn matches_leaf_tag(__tag: ::core::primitive::u8) -> ::core::primitive::bool {
                #matches_leaf_body
            }

            #[allow(unused_variables)]
            fn matches_exact_leaf_tag(__tag: ::core::primitive::u8) -> ::core::primitive::bool {
                #matches_exact_leaf_body
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Encode for #ident #ty_generics {
            fn encode(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                if !__w.enter() {
                    return;
                }
                match self {
                    #(#encode_arms)*
                }
                __w.leave();
            }
        }

        impl #impl_generics crate::baml_bridge::codec::EncodeDynamic for #ident #ty_generics {
            fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                <Self as crate::baml_bridge::codec::Encode>::encode(self, __w);
            }
        }

        impl #impl_generics crate::baml_bridge::codec::FromDynamic for #ident #ty_generics {
            #[allow(
                unused_variables,
                unreachable_code,
                clippy::cast_precision_loss,
                clippy::match_single_binding,
                clippy::single_match
            )]
            fn from_dynamic(
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __start = __r.position();
                let __tag = __r.u8()?;
                #from_dynamic_dispatch
                __r.seek(__start);
                ::std::result::Result::Ok(::std::option::Option::None)
            }

            #[allow(unused_variables, unreachable_code)]
            fn from_resolved_handle(
                __linked: ::std::sync::Arc<crate::baml_bridge::Linked>,
                __handle: crate::baml_bridge::Handle,
                __kind: ::core::primitive::u8,
                __rtid: ::core::primitive::u32,
                __actual: ::std::sync::Arc<crate::baml_bridge::RealizedTy>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                #(#handle_resolved_arms)*
                ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                    expected: #name,
                    got: "another handle type",
                })
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Decode for #ident #ty_generics {
            fn decode(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::FromDynamic>::from_dynamic(__r)?.ok_or(
                    crate::baml_bridge::DecodeError::WrongType {
                        expected: #name,
                        got: "another union arm",
                    },
                )
            }
        }
    }
}

/// Emits a zero-rewind single-tag `match __tag` for unions without generic/nested
/// leaf arms: every inline leaf payload is read ONCE (zero `String` heap allocation
/// for string literal arms), and `tag::REF_HANDLE` dispatches deterministically
/// via `RealizedTy`.
#[allow(clippy::too_many_lines)]
fn emit_concrete_union_tag_dispatch(
    union_enum: &UnionEnum,
    ctx: &TyCtx<'_>,
    ref_handle_match_arm: &TokenStream,
) -> TokenStream {
    let analysis = ctx.analysis;
    let mut str_lits: Vec<(String, TokenStream)> = Vec::new();
    let mut str_arm: Option<proc_macro2::Ident> = None;
    let mut int_lits: Vec<(i64, TokenStream)> = Vec::new();
    let mut int_arm: Option<proc_macro2::Ident> = None;
    let mut float_lits: Vec<(f64, TokenStream)> = Vec::new();
    let mut float_arm: Option<proc_macro2::Ident> = None;
    let mut bool_lits: Vec<(bool, TokenStream)> = Vec::new();
    let mut bool_arm: Option<proc_macro2::Ident> = None;
    let mut null_arm: Option<proc_macro2::Ident> = None;
    let mut bytes_arm: Option<proc_macro2::Ident> = None;
    let mut bigint_lits: Vec<(String, TokenStream)> = Vec::new();
    let mut bigint_arm: Option<proc_macro2::Ident> = None;
    let mut int_widening_arms: Vec<TokenStream> = Vec::new();
    let mut enum_variant_arms: Vec<TokenStream> = Vec::new();
    let mut enum_arms: Vec<TokenStream> = Vec::new();
    let mut host_value_arm: Option<proc_macro2::Ident> = None;
    let mut json_arm: Option<proc_macro2::Ident> = None;
    let mut unknown_arm: Option<proc_macro2::Ident> = None;

    for &idx in &union_enum.trial_order {
        let arm = &union_enum.arms[idx];
        let variant = idents::ident(&arm.variant);
        match &arm.kind {
            UnionArmKind::Literal(lit) => match lit {
                baml_base::Literal::String(s) => {
                    str_lits.push((s.clone(), quote! { Self::#variant }));
                }
                baml_base::Literal::Int(i) => {
                    int_lits.push((*i, quote! { Self::#variant }));
                }
                baml_base::Literal::Float(f) => {
                    let fv = f.parse::<f64>().unwrap_or(f64::NAN);
                    float_lits.push((fv, quote! { Self::#variant }));
                }
                baml_base::Literal::Bool(b) => {
                    bool_lits.push((*b, quote! { Self::#variant }));
                }
                baml_base::Literal::Bigint(b) => {
                    bigint_lits.push((b.to_string(), quote! { Self::#variant }));
                }
            },
            UnionArmKind::Payload(ty) => match resolve(ty, analysis) {
                Ty::Literal(lit, ..) => match lit {
                    baml_base::Literal::String(s) => {
                        let s_str = s.as_str();
                        str_lits.push((
                            s.clone(),
                            quote! { Self::#variant(::std::string::String::from(#s_str)) },
                        ));
                    }
                    baml_base::Literal::Int(i) => {
                        int_lits.push((*i, quote! { Self::#variant(#i) }));
                    }
                    baml_base::Literal::Float(f) => {
                        let fv = f.parse::<f64>().unwrap_or(f64::NAN);
                        float_lits.push((fv, quote! { Self::#variant(#fv) }));
                    }
                    baml_base::Literal::Bool(b) => {
                        bool_lits.push((*b, quote! { Self::#variant(#b) }));
                    }
                    baml_base::Literal::Bigint(b) => {
                        let s = b.to_string();
                        bigint_lits.push((
                            s.clone(),
                            quote! {
                                Self::#variant(
                                    <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#s)
                                        .unwrap_or_default()
                                )
                            },
                        ));
                    }
                },
                Ty::String => {
                    str_arm.get_or_insert(variant);
                }
                Ty::Int => {
                    int_arm.get_or_insert(variant);
                }
                Ty::Float => {
                    if float_arm.is_none() {
                        int_widening_arms.push(quote! {
                            return ::std::result::Result::Ok(::std::option::Option::Some(
                                Self::#variant(__v as ::core::primitive::f64),
                            ));
                        });
                        float_arm = Some(variant);
                    }
                }
                Ty::Bool => {
                    bool_arm.get_or_insert(variant);
                }
                Ty::Null => {
                    null_arm.get_or_insert(variant);
                }
                Ty::Uint8Array => {
                    bytes_arm.get_or_insert(variant);
                }
                Ty::Bigint => {
                    if bigint_arm.is_none() {
                        int_widening_arms.push(quote! {
                            return ::std::result::Result::Ok(::std::option::Option::Some(
                                Self::#variant(crate::baml_bridge::BigInt::from(__v)),
                            ));
                        });
                        bigint_arm = Some(variant);
                    }
                }
                Ty::EnumVariant(ename, var_name) => {
                    let k = analysis.native.type_number(ename);
                    let path = translate_ty::type_path(ename, analysis);
                    let v_ident = idents::ident(analysis.names.variant(ename, var_name));
                    if let Some(var_idx) = analysis
                        .native
                        .enum_variants
                        .get(ename)
                        .and_then(|vs| vs.iter().position(|v| v == var_name.as_str()))
                        .and_then(|i| u32::try_from(i).ok())
                    {
                        enum_variant_arms.push(quote! {
                            if __r.is_type(__tid, #k)? && __var == #var_idx {
                                return ::std::result::Result::Ok(::std::option::Option::Some(
                                    Self::#variant(#path::#v_ident),
                                ));
                            }
                        });
                    }
                }
                Ty::Enum(ename) => {
                    let k = analysis.native.type_number(ename);
                    let fqn = ename.to_string();
                    let path = translate_ty::type_path(ename, analysis);
                    let var_matches: Vec<TokenStream> = analysis
                        .native
                        .enum_variants
                        .get(ename)
                        .map(|vs| {
                            vs.iter()
                                .enumerate()
                                .map(|(i, v)| {
                                    let idx_u32 = u32::try_from(i).unwrap_or(u32::MAX);
                                    let v_ident = idents::ident(
                                        analysis.names.variant(ename, &baml_base::Name::new(v)),
                                    );
                                    quote! {
                                        #idx_u32 => ::std::result::Result::Ok(::std::option::Option::Some(
                                            Self::#variant(#path::#v_ident),
                                        ))
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    enum_arms.push(quote! {
                        if __r.is_type(__tid, #k)? {
                            return match __var {
                                #(#var_matches,)*
                                __index => ::std::result::Result::Err(
                                    crate::baml_bridge::DecodeError::UnknownEnumVariant {
                                        enum_fqn: #fqn,
                                        got: ::std::format!("#{__index}"),
                                    },
                                ),
                            };
                        }
                    });
                }
                Ty::Class(n, _) if analysis.crossing(n) == Some(ClassCrossing::HostValue) => {
                    host_value_arm.get_or_insert(variant);
                }
                Ty::TypeAlias(n) if translate_ty::is_canonical_json(n) => {
                    json_arm.get_or_insert(variant);
                }
                Ty::Unknown => {
                    unknown_arm.get_or_insert(variant);
                }
                _ => {}
            },
        }
    }

    let mut match_arms = Vec::new();

    if !str_lits.is_empty() || str_arm.is_some() || json_arm.is_some() || unknown_arm.is_some() {
        let fallback = if let Some(v) = &str_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(::std::borrow::ToOwned::to_owned(__s)),
                ));
            }
        } else if let Some(v) = &json_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::serde_json::Value::String(
                        ::std::borrow::ToOwned::to_owned(__s),
                    )),
                ));
            }
        } else if let Some(v) = &unknown_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::Value::String(
                        ::std::borrow::ToOwned::to_owned(__s),
                    )),
                ));
            }
        } else {
            TokenStream::new()
        };
        if str_lits.is_empty() {
            match_arms.push(quote! {
                crate::baml_bridge::tag::STRING => {
                    let __s = __r.str()?;
                    #fallback
                }
            });
        } else {
            let lit_branches = str_lits.iter().map(|(s, ctor)| {
                let s = s.as_str();
                quote! { #s => return ::std::result::Result::Ok(::std::option::Option::Some(#ctor)), }
            });
            match_arms.push(quote! {
                crate::baml_bridge::tag::STRING => {
                    let __s = __r.str()?;
                    match __s {
                        #(#lit_branches)*
                        _ => { #fallback }
                    }
                }
            });
        }
    }

    if !int_lits.is_empty()
        || int_arm.is_some()
        || !bigint_lits.is_empty()
        || !int_widening_arms.is_empty()
        || json_arm.is_some()
        || unknown_arm.is_some()
    {
        let lit_branches = int_lits.iter().map(|(i, ctor)| {
            quote! { #i => return ::std::result::Result::Ok(::std::option::Option::Some(#ctor)), }
        });
        let bigint_lit_checks = bigint_lits.iter().map(|(s, ctor)| {
            quote! {
                if crate::baml_bridge::BigInt::from(__v)
                    == <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#s)
                        .unwrap_or_default()
                {
                    return ::std::result::Result::Ok(::std::option::Option::Some(#ctor));
                }
            }
        });
        let exact_int = int_arm.as_ref().map(|v| {
            quote! { return ::std::result::Result::Ok(::std::option::Option::Some(Self::#v(__v))); }
        });
        let json_or_unknown = if let Some(v) = &json_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::serde_json::Value::Number(__v.into())),
                ));
            }
        } else if let Some(v) = &unknown_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::Value::Int(__v)),
                ));
            }
        } else {
            TokenStream::new()
        };
        let after_lits = quote! {
            #exact_int
            #(#bigint_lit_checks)*
            #(#int_widening_arms)*
            #json_or_unknown
        };
        if int_lits.is_empty() {
            match_arms.push(quote! {
                crate::baml_bridge::tag::INT => {
                    let __v = __r.i64()?;
                    #after_lits
                }
            });
        } else {
            match_arms.push(quote! {
                crate::baml_bridge::tag::INT => {
                    let __v = __r.i64()?;
                    match __v {
                        #(#lit_branches)*
                        _ => { #after_lits }
                    }
                }
            });
        }
    }

    if !float_lits.is_empty() || float_arm.is_some() || json_arm.is_some() || unknown_arm.is_some()
    {
        let lit_checks = float_lits.iter().map(|(fv, ctor)| {
            quote! {
                if __v.to_bits() == (#fv as ::core::primitive::f64).to_bits() {
                    return ::std::result::Result::Ok(::std::option::Option::Some(#ctor));
                }
            }
        });
        let fallback = if let Some(v) = &float_arm {
            quote! { return ::std::result::Result::Ok(::std::option::Option::Some(Self::#v(__v))); }
        } else if let Some(v) = &json_arm {
            quote! {
                if let ::std::option::Option::Some(__n) = crate::baml_bridge::serde_json::Number::from_f64(__v) {
                    return ::std::result::Result::Ok(::std::option::Option::Some(
                        Self::#v(crate::baml_bridge::serde_json::Value::Number(__n)),
                    ));
                }
            }
        } else if let Some(v) = &unknown_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::Value::Float(__v)),
                ));
            }
        } else {
            TokenStream::new()
        };
        match_arms.push(quote! {
            crate::baml_bridge::tag::FLOAT => {
                let __v = __r.f64()?;
                #(#lit_checks)*
                #fallback
            }
        });
    }

    if !bool_lits.is_empty() || bool_arm.is_some() || json_arm.is_some() || unknown_arm.is_some() {
        let lit_checks = bool_lits.iter().map(|(b, ctor)| {
            quote! {
                if __v == #b {
                    return ::std::result::Result::Ok(::std::option::Option::Some(#ctor));
                }
            }
        });
        let fallback = if let Some(v) = &bool_arm {
            quote! { return ::std::result::Result::Ok(::std::option::Option::Some(Self::#v(__v))); }
        } else if let Some(v) = &json_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::serde_json::Value::Bool(__v)),
                ));
            }
        } else if let Some(v) = &unknown_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::Value::Bool(__v)),
                ));
            }
        } else {
            TokenStream::new()
        };
        match_arms.push(quote! {
            crate::baml_bridge::tag::BOOL => {
                let __v = __r.bool()?;
                #(#lit_checks)*
                #fallback
            }
        });
    }

    if null_arm.is_some() || json_arm.is_some() || unknown_arm.is_some() {
        let body = if let Some(v) = &null_arm {
            quote! { return ::std::result::Result::Ok(::std::option::Option::Some(Self::#v(()))); }
        } else if let Some(v) = &json_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::serde_json::Value::Null),
                ));
            }
        } else if let Some(v) = &unknown_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::Value::Null),
                ));
            }
        } else {
            TokenStream::new()
        };
        match_arms.push(quote! {
            crate::baml_bridge::tag::NULL => { #body }
        });
    }

    if bytes_arm.is_some() || unknown_arm.is_some() {
        let body = if let Some(v) = &bytes_arm {
            quote! { return ::std::result::Result::Ok(::std::option::Option::Some(Self::#v(__r.bytes()?))); }
        } else if let Some(v) = &unknown_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::Value::Bytes(__r.bytes()?)),
                ));
            }
        } else {
            TokenStream::new()
        };
        match_arms.push(quote! {
            crate::baml_bridge::tag::BYTES => { #body }
        });
    }

    if !bigint_lits.is_empty()
        || bigint_arm.is_some()
        || json_arm.is_some()
        || unknown_arm.is_some()
    {
        let lit_checks = bigint_lits.iter().map(|(s, ctor)| {
            quote! {
                if __v
                    == <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#s)
                        .unwrap_or_default()
                {
                    return ::std::result::Result::Ok(::std::option::Option::Some(#ctor));
                }
            }
        });
        let fallback = if let Some(v) = &bigint_arm {
            quote! { return ::std::result::Result::Ok(::std::option::Option::Some(Self::#v(__v))); }
        } else if let Some(v) = &json_arm {
            quote! {
                __r.seek(__start);
                return crate::baml_bridge::decode_json(__r)
                    .map(Self::#v)
                    .map(::std::option::Option::Some);
            }
        } else if let Some(v) = &unknown_arm {
            quote! {
                return ::std::result::Result::Ok(::std::option::Option::Some(
                    Self::#v(crate::baml_bridge::Value::BigInt(__v)),
                ));
            }
        } else {
            TokenStream::new()
        };
        match_arms.push(quote! {
            crate::baml_bridge::tag::BIGINT => {
                let __v = __r.bigint()?;
                #(#lit_checks)*
                #fallback
            }
        });
    }

    if !enum_variant_arms.is_empty() || !enum_arms.is_empty() || unknown_arm.is_some() {
        let unknown_fallback = unknown_arm.as_ref().map(|v| {
            quote! {
                __r.seek(__start);
                return crate::baml_bridge::decode_dynamic(__r)
                    .map(Self::#v)
                    .map(::std::option::Option::Some);
            }
        });
        match_arms.push(quote! {
            crate::baml_bridge::tag::ENUM => {
                let __tid = __r.u32()?;
                let __var = __r.u32()?;
                #(#enum_variant_arms)*
                #(#enum_arms)*
                #unknown_fallback
            }
        });
    }

    if host_value_arm.is_some() || unknown_arm.is_some() {
        let body = if let Some(v) = &host_value_arm {
            quote! {
                __r.seek(__start);
                return <crate::baml_bridge::HostValue as crate::baml_bridge::codec::Decode>::decode(__r)
                    .map(Self::#v)
                    .map(::std::option::Option::Some);
            }
        } else if let Some(v) = &unknown_arm {
            quote! {
                __r.seek(__start);
                return crate::baml_bridge::decode_dynamic(__r)
                    .map(Self::#v)
                    .map(::std::option::Option::Some);
            }
        } else {
            TokenStream::new()
        };
        match_arms.push(quote! {
            crate::baml_bridge::tag::HOST_VALUE => { #body }
        });
    }

    let wildcard_arm = if let Some(v) = &unknown_arm {
        quote! {
            _ => {
                __r.seek(__start);
                return crate::baml_bridge::decode_dynamic(__r)
                    .map(Self::#v)
                    .map(::std::option::Option::Some);
            }
        }
    } else {
        quote! { _ => {} }
    };

    quote! {
        match __tag {
            #(#match_arms)*
            #ref_handle_match_arm
            #wildcard_arm
        }
    }
}

/// Emits tag dispatch for generic/recursive unions (`Either<L, R>`, `StringOrT<T>`,
/// `Tree | string`): `tag::REF_HANDLE` uses the exact same deterministic zero-rewind
/// `RealizedTy` dispatch, while inline leaf tags run in two passes:
/// 1. Exact leaf tag matches (concrete non-widening arms + `TypeVar`/nested arms
///    whose `matches_exact_leaf_tag(__tag)` holds) so e.g. `T = int` in `T | float`
///    claims `tag::INT` without precision loss.
/// 2. Widening conversions (`float`/`bigint` on `tag::INT`) and catch-alls
///    (`Value`/`Json` or non-exact `TypeVar`/nested matches).
fn emit_generic_union_tag_dispatch(
    union_enum: &UnionEnum,
    ctx: &TyCtx<'_>,
    ref_handle_match_arm: &TokenStream,
) -> TokenStream {
    let analysis = ctx.analysis;
    let mut leaf_indices = union_enum.trial_order.clone();
    leaf_indices.sort_by_key(|&idx| {
        crate::bridge3::union_trial_priority(&union_enum.arms[idx].kind, analysis)
    });
    let build_arm_check = |arm: &crate::unions::UnionArm,
                           tag_guard: TokenStream|
     -> Option<TokenStream> {
        let variant = idents::ident(&arm.variant);
        match &arm.kind {
            UnionArmKind::Literal(lit) => {
                let check_payload = match lit {
                    baml_base::Literal::String(s) => {
                        let s = s.as_str();
                        quote! { __r.str()? == #s }
                    }
                    baml_base::Literal::Int(i) => quote! { __r.i64()? == #i },
                    baml_base::Literal::Bool(b) => quote! { __r.bool()? == #b },
                    baml_base::Literal::Float(f) => {
                        let fv = f.parse::<f64>().unwrap_or(f64::NAN);
                        quote! { __r.f64()?.to_bits() == (#fv as ::core::primitive::f64).to_bits() }
                    }
                    baml_base::Literal::Bigint(b) => {
                        let s = b.to_string();
                        quote! {
                            (__tag == crate::baml_bridge::tag::BIGINT
                                && __r.bigint()?
                                    == <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#s)
                                        .unwrap_or_default())
                            || (__tag == crate::baml_bridge::tag::INT
                                && crate::baml_bridge::BigInt::from(__r.i64()?)
                                    == <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#s)
                                        .unwrap_or_default())
                        }
                    }
                };
                Some(quote! {
                    if #tag_guard {
                        __r.seek(__start + 1);
                        if #check_payload {
                            return ::std::result::Result::Ok(::std::option::Option::Some(Self::#variant));
                        }
                    }
                })
            }
            UnionArmKind::Payload(ty) => {
                let read = thrown(ty, ctx)?;
                Some(quote! {
                    if #tag_guard {
                        __r.seek(__start);
                        if let ::std::option::Option::Some(__value) = #read {
                            return ::std::result::Result::Ok(::std::option::Option::Some(Self::#variant(__value)));
                        }
                    }
                })
            }
        }
    };

    let mut exact_checks = Vec::new();
    for &idx in &leaf_indices {
        let arm = &union_enum.arms[idx];
        if let Some(tag_guard) = arm_exact_leaf_tag_check(&arm.kind, ctx)
            && let Some(check) = build_arm_check(arm, tag_guard)
        {
            exact_checks.push(check);
        }
    }

    let mut fallback_checks = Vec::new();
    for &idx in &leaf_indices {
        let arm = &union_enum.arms[idx];
        if let Some(tag_guard) = arm_widening_or_catchall_leaf_tag_check(&arm.kind, ctx)
            && let Some(check) = build_arm_check(arm, tag_guard)
        {
            fallback_checks.push(check);
        }
    }

    quote! {
        match __tag {
            #ref_handle_match_arm
            _ => {
                #(#exact_checks)*
                #(#fallback_checks)*
            }
        }
    }
}

// ───────────── functions ─────────────

pub(crate) struct Param<'a> {
    pub(crate) ident: proc_macro2::Ident,
    pub(crate) baml_name: &'a str,
    pub(crate) ty: &'a Ty,
    pub(crate) has_default: bool,
    pub(crate) value: TokenStream,
}

pub(crate) struct Bodies {
    pub(crate) call: TokenStream,
    pub(crate) call_with: TokenStream,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn function_bodies(
    library_fqn: &str,
    receiver: Option<&(&Name, TokenStream)>,
    params: &[Param<'_>],
    ret: &Ty,
    throws: Option<&Ty>,
    converts: &[TokenStream],
    control: &proc_macro2::Ident,
    type_params: &[String],
    local: bool,
    ctx: &TyCtx<'_>,
) -> Bodies {
    let analysis = ctx.analysis;
    let receiver_ty = receiver.as_ref().map(|(class, _)| {
        let args: Vec<Ty> = analysis
            .native
            .class_params(class)
            .iter()
            .enumerate()
            .map(|(i, p)| {
                Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
                    u32::try_from(i).unwrap_or(u32::MAX),
                    baml_base::Name::new(p),
                ))
            })
            .collect();
        Ty::Class((*class).clone(), args.into())
    });
    let mut shape_params: Vec<(&str, &Ty, bool)> = Vec::new();
    if let Some(ty) = &receiver_ty {
        shape_params.push(("self", ty, false));
    }
    shape_params.extend(params.iter().map(|p| (p.baml_name, p.ty, p.has_default)));
    let shape = function_shape(&shape_params, ret, type_params, analysis);
    let number = analysis
        .native
        .add_function(library_fqn.to_string(), shape, local);

    let mut used_locals: std::collections::HashSet<String> =
        params.iter().map(|q| q.ident.to_string()).collect();
    let mut local_ident = |p: &Param<'_>| {
        let name = p.ident.to_string();
        if name.starts_with("__") {
            let mut local = format!("{name}_");
            while used_locals.contains(&local) {
                local.push('_');
            }
            used_locals.insert(local.clone());
            quote::format_ident!("{local}")
        } else {
            p.ident.clone()
        }
    };
    let call_options = quote::format_ident!("__baml_call_options");
    let total_args = usize::from(receiver.is_some()) + params.len();
    let mut binds = Vec::new();
    let mut writes = Vec::new();
    if let Some((_, value)) = &receiver {
        writes.push(quote! {
            crate::baml_bridge::codec::Encode::encode(#value, __w);
        });
    }
    for p in params {
        let name = p.baml_name;
        let arg = local_ident(p);
        let value = &p.value;
        if arg != value.to_string() {
            binds.push(quote! { let #arg = #value; });
        }
        let check = quote! {
            if let ::std::option::Option::Some(__error) = __w.take_error() {
                return ::std::result::Result::Err(crate::baml_bridge::ArgumentError {
                    name: ::std::string::String::from(#name),
                    error: __error,
                });
            }
        };
        if let Ty::Function { .. } = p.ty {
            writes.push(quote! { __w.host_fn(#arg); });
            continue;
        }
        if p.has_default {
            let inner = encode(p.ty, &quote! { __set }, ctx);
            writes.push(quote! {
                match #arg {
                    crate::baml_bridge::OptionalArg::Unset => __w.slot_omitted(),
                    crate::baml_bridge::OptionalArg::Set(__set) => { #inner }
                }
                #check
            });
        } else {
            let inner = encode(p.ty, &quote! { #arg }, ctx);
            writes.push(quote! { #inner #check });
        }
    }
    let ret_value = decode(ret, ctx);
    let filtered = throws.and_then(|ty| unions::filter_throws_type(ty, analysis));
    let read_thrown = filtered.as_ref().and_then(|ty| thrown(ty, ctx));
    let thrown_value = read_thrown.unwrap_or_else(|| quote! { ::std::option::Option::None });
    let ret_body = quote! { ::std::result::Result::Ok(#ret_value) };
    let args = quote! {
        |__w: &mut crate::baml_bridge::Writer<'_>| -> ::std::result::Result<(), crate::baml_bridge::ArgumentError> {
            __w.count(#total_args);
            #(#writes)*
            ::std::result::Result::Ok(())
        },
        |__r: &mut crate::baml_bridge::Reader<'_>| #ret_body,
        |__r: &mut crate::baml_bridge::Reader<'_>| ::std::result::Result::Ok(#thrown_value),
    };
    let is_async = analysis.client_mode == crate::ClientMode::Async;
    let (call_method, generic_args) = if type_params.is_empty() {
        let method = if is_async {
            quote! { call }
        } else {
            quote! { call_sync }
        };
        (method, TokenStream::new())
    } else {
        let args = type_params.iter().map(|p| {
            let ident = idents::ident(p);
            quote! { crate::baml_bridge::TypeArg::of::<#ident>() }
        });
        let method = if is_async {
            quote! { call_generic }
        } else {
            quote! { call_generic_sync }
        };
        (method, quote! { &[#(#args),*], })
    };
    let await_suffix = if is_async {
        quote! { .await }
    } else {
        TokenStream::new()
    };
    let call = quote! {
        #(#converts)*
        #(#binds)*
        crate::_native::library()
            .map_err(crate::baml_bridge::Error::Sdk)?
            .#call_method(#number, #generic_args crate::baml_bridge::CallOptions::new(), #args)
            #await_suffix
    };
    let call_with = quote! {
        #(#converts)*
        #(#binds)*
        let #call_options: crate::baml_bridge::CallOptions = ::std::convert::Into::<crate::BamlOptions>::into(#control).into();
        crate::_native::library()
            .map_err(crate::baml_bridge::Error::Sdk)?
            .#call_method(#number, #generic_args #call_options, #args)
            #await_suffix
    };
    Bodies { call, call_with }
}

fn ty_contains_type_var(ty: &Ty) -> bool {
    match ty {
        Ty::TypeVar(_) | Ty::AssociatedTypeProjection { .. } => true,
        Ty::List(inner) => ty_contains_type_var(inner),
        Ty::Map { key, value, .. } => ty_contains_type_var(key) || ty_contains_type_var(value),
        Ty::Union(items) | Ty::Tuple(items) => items.iter().any(ty_contains_type_var),
        Ty::Class(_, args) => args.iter().any(ty_contains_type_var),
        Ty::Interface(_, args, assoc) => {
            args.iter().any(ty_contains_type_var)
                || assoc.iter().any(|(_, t)| ty_contains_type_var(t))
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params.iter().any(|p| ty_contains_type_var(&p.ty))
                || ty_contains_type_var(ret)
                || ty_contains_type_var(throws)
        }
        Ty::Future(val, err) => ty_contains_type_var(val) || ty_contains_type_var(err),
        _ => false,
    }
}

/// Bridge3 ref-returning function bodies (Format v7 flat slots).
#[allow(clippy::too_many_arguments)]
pub(crate) fn function_bodies_ref(
    library_fqn: &str,
    receiver: Option<&(&Name, TokenStream)>,
    params: &[RefParam<'_>],
    ret: &Ty,
    throws: Option<&Ty>,
    converts: &[TokenStream],
    control: &proc_macro2::Ident,
    local: bool,
    ctx: &TyCtx<'_>,
) -> Bodies {
    let analysis = ctx.analysis;
    let receiver_ty = receiver
        .as_ref()
        .map(|(class, _)| Ty::Class((*class).clone(), Box::new([])));
    let mut shape_params: Vec<(&str, &Ty, bool)> = Vec::new();
    if let Some(ty) = &receiver_ty {
        shape_params.push(("self", ty, false));
    }
    shape_params.extend(params.iter().map(|p| (p.baml_name, p.ty, p.has_default)));
    let shape = function_shape(&shape_params, ret, &[], analysis);
    let number = analysis
        .native
        .add_function(library_fqn.to_string(), shape, local);

    let call_options = quote::format_ident!("__baml_b3_call_options");
    let total_args = usize::from(receiver.is_some()) + params.len();
    let mut writes = Vec::new();
    if let Some((_, value)) = &receiver {
        writes.push(quote! {
            crate::baml_bridge::codec::Encode::encode(#value, __w);
        });
    }
    for p in params {
        let name = p.baml_name;
        let check = quote! {
            if let ::std::option::Option::Some(__baml_b3_err) = __w.take_error() {
                return ::std::result::Result::Err(crate::baml_bridge::ArgumentError {
                    name: ::std::string::String::from(#name),
                    error: __baml_b3_err,
                });
            }
        };
        let write_stmt = &p.encode_arg;
        writes.push(quote! {
            #write_stmt
            #check
        });
    }

    let ret_body = crate::bridge3::decode_ref_expr(ret, ctx);
    let filtered = throws.and_then(|ty| unions::filter_throws_type(ty, analysis));
    let thrown_body = match filtered.as_ref() {
        Some(ty) => {
            if !ty_contains_type_var(ty)
                && let Ok(rty) = crate::bridge3::ref_ty(ty, ctx)
            {
                quote! { <#rty as crate::baml_bridge::codec::FromDynamic>::from_dynamic(__r) }
            } else {
                let read =
                    thrown(ty, ctx).unwrap_or_else(|| quote! { ::std::option::Option::None });
                quote! { ::std::result::Result::Ok(#read) }
            }
        }
        None => quote! { ::std::result::Result::Ok(::std::option::Option::None) },
    };

    let args = quote! {
        |__w: &mut crate::baml_bridge::Writer<'_>| -> ::std::result::Result<(), crate::baml_bridge::ArgumentError> {
            __w.count(#total_args);
            #(#writes)*
            ::std::result::Result::Ok(())
        },
        |__r: &mut crate::baml_bridge::Reader<'_>| #ret_body,
        |__r: &mut crate::baml_bridge::Reader<'_>| #thrown_body,
    };

    let is_async = analysis.client_mode == crate::ClientMode::Async;
    let call_method = if is_async {
        quote! { call }
    } else {
        quote! { call_sync }
    };
    let await_suffix = if is_async {
        quote! { .await }
    } else {
        TokenStream::new()
    };
    let call = quote! {
        #(#converts)*
        crate::_native::library()
            .map_err(crate::baml_bridge::Error::Sdk)?
            .#call_method(#number, crate::baml_bridge::CallOptions::new(), #args)
            #await_suffix
    };
    let call_with = quote! {
        #(#converts)*
        let #call_options: crate::baml_bridge::CallOptions = ::std::convert::Into::<crate::BamlOptions>::into(#control).into();
        crate::_native::library()
            .map_err(crate::baml_bridge::Error::Sdk)?
            .#call_method(#number, #call_options, #args)
            #await_suffix
    };
    Bodies { call, call_with }
}

pub(crate) struct RefParam<'a> {
    pub(crate) baml_name: &'a str,
    pub(crate) ty: &'a Ty,
    pub(crate) has_default: bool,
    pub(crate) encode_arg: TokenStream,
}

// ───────────── crate files ─────────────

pub(crate) fn render_native_module(analysis: &Analysis, lib_name: &str) -> String {
    let tables = &analysis.native;
    let functions = tables.functions.borrow();
    let function_entries = functions.iter().map(|(name, shape, local)| {
        quote! { crate::baml_bridge::FunctionDecl { name: #name, shape: #shape, local: #local } }
    });
    let types = tables
        .types
        .iter()
        .zip(&tables.type_names)
        .map(|(name, pool_name)| {
            let shape = type_shape(pool_name, analysis);
            quote! { crate::baml_bridge::TypeDecl { name: #name, shape: #shape } }
        });
    let env = format!("{}_LIBRARY", lib_name.to_ascii_uppercase());
    crate::render_rust_file(
        crate::RUST_BANNER,
        quote! {
            //! The tables the runtime links to the loaded library's ids, and
            //! the library this SDK calls, loaded on first use.

            static PROGRAM: crate::baml_bridge::Program = crate::baml_bridge::Program {
                functions: &[#(#function_entries),*],
                types: &[#(#types),*],
            };

            static LIBRARY: crate::baml_bridge::LibrarySlot =
                crate::baml_bridge::LibrarySlot::new(&PROGRAM, #lib_name, #env)
                    .with_fallback_dir(::core::env!("CARGO_MANIFEST_DIR"));

            #[inline]
            pub(crate) fn library() -> ::std::result::Result<&'static crate::baml_bridge::Library, crate::baml_bridge::SdkError> {
                LIBRARY.get()
            }

            pub fn init() -> ::std::result::Result<(), crate::baml_bridge::Error> {
                LIBRARY.init().map_err(crate::baml_bridge::Error::Sdk)
            }

            pub fn init_with_path(path: impl ::std::convert::AsRef<::std::path::Path>) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                LIBRARY.init_with_path(path.as_ref()).map_err(crate::baml_bridge::Error::Sdk)
            }

            pub fn init_with_config(config: crate::baml_bridge::InitConfig) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                LIBRARY.init_with_config(config).map_err(crate::baml_bridge::Error::Sdk)
            }

            pub fn library_path() -> ::std::path::PathBuf {
                LIBRARY.path()
            }

            pub fn library_handle() -> ::std::result::Result<&'static crate::baml_bridge::Library, crate::baml_bridge::Error> {
                LIBRARY.get().map_err(crate::baml_bridge::Error::Sdk)
            }

            /// Runtime ABI metadata (`format`, `capabilities`, `interface_digest`, `handles`).
            pub fn abi_info() -> ::std::result::Result<crate::baml_bridge::AbiInfo, crate::baml_bridge::Error> {
                LIBRARY.abi_info().map_err(crate::baml_bridge::Error::Sdk)
            }
        },
    )
}

pub(crate) fn root_items(analysis: &Analysis) -> TokenStream {
    let token = analysis
        .emitted
        .iter()
        .find(|name| name.to_string() == "baml.spawn.CancelToken")
        .map(|name| translate_ty::type_path(name, analysis));
    let (cancel_field, cancel_method, cancel_from, cancel_into) = match &token {
        Some(path) => (
            quote! { cancel: ::std::option::Option<#path>, },
            quote! {
                /// Cancels the call when `token` fires (cancelling the call
                /// never fires the token).
                pub fn cancel(mut self, token: #path) -> Self { self.cancel = ::std::option::Option::Some(token); self }
            },
            quote! {
                impl ::std::convert::From<#path> for BamlOptions {
                    fn from(value: #path) -> Self { Self::new().cancel(value) }
                }
                impl ::std::convert::From<&#path> for BamlOptions {
                    fn from(value: &#path) -> Self { Self::new().cancel(::std::clone::Clone::clone(value)) }
                }
                impl ::std::convert::From<#path> for crate::baml_bridge::CallOptions {
                    fn from(value: #path) -> Self { crate::baml_bridge::CallOptions::new().cancel(&value) }
                }
                impl ::std::convert::From<&#path> for crate::baml_bridge::CallOptions {
                    fn from(value: &#path) -> Self { crate::baml_bridge::CallOptions::new().cancel(value) }
                }
            },
            quote! {
                if let ::std::option::Option::Some(token) = &value.cancel {
                    options = options.cancel(token);
                }
            },
        ),
        None => (
            TokenStream::new(),
            TokenStream::new(),
            TokenStream::new(),
            TokenStream::new(),
        ),
    };
    quote! {
        mod _native;
        pub use _native::{abi_info, init, init_with_config, init_with_path, library_handle, library_path};
        pub use crate::baml_bridge::{
            AbiInfo, FnRef, FutureRef, HandleError, ListRef, MapRef, RefObject, TupleRef, WeakRef,
        };
        pub type BamlError<E = ::core::convert::Infallible> = crate::baml_bridge::Error<E>;
        #[allow(dead_code, unused_imports, clippy::all)]
        pub mod baml_bridge;

        impl<T: crate::baml_bridge::codec::BamlType> crate::baml_bridge::ListRef<T> {
            /// Allocates a new live BAML list on `bex2_heap` from an iterator of items.
            pub fn new<I, Item>(items: I) -> ::std::result::Result<Self, crate::baml_bridge::Error>
            where
                I: ::core::iter::IntoIterator<Item = Item>,
                Item: crate::baml_bridge::SlotInput<T>,
            {
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                Self::alloc_in(__lib.linked(), items).map_err(::std::convert::From::from)
            }

            /// Allocates a new empty live BAML list on `bex2_heap`.
            pub fn empty() -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                Self::alloc_empty_in(__lib.linked()).map_err(::std::convert::From::from)
            }
        }

        impl<
            K: crate::baml_bridge::codec::BamlType,
            V: crate::baml_bridge::codec::BamlType,
        > crate::baml_bridge::MapRef<K, V>
        {
            /// Allocates a new live BAML map on `bex2_heap` from an iterator of `(key, value)` pairs.
            pub fn new<I, KI, VI>(entries: I) -> ::std::result::Result<Self, crate::baml_bridge::Error>
            where
                I: ::core::iter::IntoIterator<Item = (KI, VI)>,
                KI: crate::baml_bridge::SlotInput<K>,
                VI: crate::baml_bridge::SlotInput<V>,
            {
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                Self::alloc_in(__lib.linked(), entries).map_err(::std::convert::From::from)
            }

            /// Allocates a new empty live BAML map on `bex2_heap`.
            pub fn empty() -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                Self::alloc_empty_in(__lib.linked()).map_err(::std::convert::From::from)
            }
        }

        macro_rules! __baml_impl_tuple_ref_new {
            ($($t:ident $it:ident),+) => {
                impl<$($t: crate::baml_bridge::codec::BamlType),+> crate::baml_bridge::TupleRef<($($t,)+)> {
                    /// Allocates a new live BAML tuple on `bex2_heap`.
                    pub fn new<$($it: crate::baml_bridge::SlotInput<$t>),+>(
                        values: ($($it,)+),
                    ) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                        let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                        Self::alloc_in(__lib.linked(), values).map_err(::std::convert::From::from)
                    }
                }
            };
        }

        __baml_impl_tuple_ref_new!(T0 I0);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9, T10 I10);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9, T10 I10, T11 I11);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9, T10 I10, T11 I11, T12 I12);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9, T10 I10, T11 I11, T12 I12, T13 I13);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9, T10 I10, T11 I11, T12 I12, T13 I13, T14 I14);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9, T10 I10, T11 I11, T12 I12, T13 I13, T14 I14, T15 I15);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9, T10 I10, T11 I11, T12 I12, T13 I13, T14 I14, T15 I15, T16 I16);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9, T10 I10, T11 I11, T12 I12, T13 I13, T14 I14, T15 I15, T16 I16, T17 I17);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9, T10 I10, T11 I11, T12 I12, T13 I13, T14 I14, T15 I15, T16 I16, T17 I17, T18 I18);
        __baml_impl_tuple_ref_new!(T0 I0, T1 I1, T2 I2, T3 I3, T4 I4, T5 I5, T6 I6, T7 I7, T8 I8, T9 I9, T10 I10, T11 I11, T12 I12, T13 I13, T14 I14, T15 I15, T16 I16, T17 I17, T18 I18, T19 I19);

        #[derive(Debug, Clone, Default)]
        pub struct BamlOptions {
            timeout_ms: ::std::option::Option<::core::primitive::u32>,
            #cancel_field
        }
        impl BamlOptions {
            pub fn new() -> Self { Self::default() }
            pub fn timeout_ms(mut self, timeout: ::core::primitive::u32) -> Self { self.timeout_ms = ::std::option::Option::Some(timeout); self }
            #cancel_method
            #[doc(hidden)]
            pub fn timeout_ms_value(&self) -> ::std::option::Option<::core::primitive::u32> { self.timeout_ms }
        }
        impl ::std::convert::From<&BamlOptions> for BamlOptions {
            fn from(value: &BamlOptions) -> Self { value.clone() }
        }
        #cancel_from
        impl ::std::convert::From<BamlOptions> for crate::baml_bridge::CallOptions {
            #[allow(unused_mut)]
            fn from(value: BamlOptions) -> Self {
                let mut options = match value.timeout_ms {
                    ::std::option::Option::Some(timeout) => crate::baml_bridge::CallOptions::new().timeout_ms(timeout),
                    ::std::option::Option::None => crate::baml_bridge::CallOptions::new(),
                };
                #cancel_into
                options
            }
        }
        impl ::std::convert::From<&BamlOptions> for crate::baml_bridge::CallOptions {
            fn from(value: &BamlOptions) -> Self {
                ::std::convert::From::from(value.clone())
            }
        }
    }
}

pub(crate) fn function_skip(
    function: &baml_sdkgen_types::Function,
    local: bool,
    is_method: bool,
    receiver_generic: bool,
    analysis: &Analysis,
) -> Option<String> {
    let _ = (local, is_method, receiver_generic);
    for arg in &function.arguments {
        if let Ty::Function { .. } = &arg.ty {
            if arg.default.is_some() {
                return Some(format!(
                    "argument `{}`: native back end: a function parameter with a default",
                    arg.name
                ));
            }
            if let Err(reason) = exact_function(&arg.ty, true, analysis) {
                return Some(format!(
                    "callback `{}`: native back end: {reason}",
                    arg.name
                ));
            }
            continue;
        }
        if let Err(u) = check(&arg.ty, analysis) {
            return Some(format!("argument `{}`: {}", arg.name, u.reason));
        }
        if mentions_host_callable(&arg.ty, analysis) {
            return Some(format!(
                "argument `{}`: native back end: only the library builds a \
                 `baml.errors.HostCallable`",
                arg.name
            ));
        }
    }
    if let Ty::Function { .. } = &function.return_type {
        if let Err(reason) = exact_function(&function.return_type, false, analysis) {
            return Some(format!("return: native back end: {reason}"));
        }
        return None;
    }
    if matches!(resolve(&function.return_type, analysis), Ty::Never) {
        return None;
    }
    if let Err(u) = check(&function.return_type, analysis) {
        return Some(format!("return: {}", u.reason));
    }
    None
}

fn exact_function(ty: &Ty, host: bool, analysis: &Analysis) -> Result<(), String> {
    let Ty::Function {
        params,
        ret,
        throws,
        ..
    } = ty
    else {
        return Err("not a function type".to_string());
    };
    for (i, p) in params.iter().enumerate() {
        check(&p.ty, analysis)
            .map_err(|u| format!("parameter {i} of the function type: {}", u.reason))?;
    }
    check(ret, analysis).map_err(|u| format!("the function type's result: {}", u.reason))?;
    if host && mentions_host_callable(ret, analysis) {
        return Err(
            "the function type returns a `baml.errors.HostCallable`, which only the library builds"
                .to_string(),
        );
    }
    match throws.as_ref() {
        Ty::Never | Ty::TypeVar(_) => Ok(()),
        other => {
            check(other, analysis).map_err(|u| format!("the function type's throws: {}", u.reason))
        }
    }
}

/// Whether a type holds a `baml.errors.HostCallable` (which only the
/// library builds, so Rust cannot send one).
fn mentions_host_callable(ty: &Ty, analysis: &Analysis) -> bool {
    match resolve(ty, analysis) {
        Ty::Class(name, _) => is_host_callable(name),
        Ty::List(inner) | Ty::Map { value: inner, .. } => mentions_host_callable(inner, analysis),
        Ty::Tuple(items) | Ty::Union(items) => {
            items.iter().any(|t| mentions_host_callable(t, analysis))
        }
        _ => false,
    }
}

struct LiteralCodec {
    write_slot: TokenStream,
    read_is: TokenStream,
    type_json: TokenStream,
}

fn literal_codec(literal: &baml_base::Literal) -> LiteralCodec {
    let json = |value: TokenStream| {
        quote! { crate::baml_bridge::literal_type(crate::baml_bridge::serde_json::json!(#value)) }
    };
    match literal {
        baml_base::Literal::String(value) => {
            let value = value.as_str();
            LiteralCodec {
                write_slot: quote! { __w.slot_string(#value); },
                read_is: quote! {
                    matches!(
                        <::std::string::String as crate::baml_bridge::codec::FromDynamic>::from_dynamic(__r)?,
                        ::std::option::Option::Some(ref __s) if __s == #value
                    )
                },
                type_json: json(quote! { #value }),
            }
        }
        baml_base::Literal::Int(value) => LiteralCodec {
            write_slot: quote! { __w.slot_int(#value); },
            read_is: quote! {
                __r.u8()? == crate::baml_bridge::tag::INT && __r.i64()? == #value
            },
            type_json: json(quote! { #value }),
        },
        baml_base::Literal::Bool(value) => LiteralCodec {
            write_slot: quote! { __w.slot_bool(#value); },
            read_is: quote! {
                __r.u8()? == crate::baml_bridge::tag::BOOL && __r.bool()? == #value
            },
            type_json: json(quote! { #value }),
        },
        baml_base::Literal::Float(text) => {
            let value = text.parse::<f64>().unwrap_or(f64::NAN);
            LiteralCodec {
                write_slot: quote! { __w.slot_float(#value); },
                read_is: quote! {
                    __r.u8()? == crate::baml_bridge::tag::FLOAT
                        && __r.f64()?.to_bits() == (#value as ::core::primitive::f64).to_bits()
                },
                type_json: json(quote! { #value }),
            }
        }
        baml_base::Literal::Bigint(b) => {
            let s = b.to_string();
            LiteralCodec {
                write_slot: quote! {
                    __w.slot_bigint(&<crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#s).unwrap_or_default());
                },
                read_is: quote! {
                    matches!(
                        <crate::baml_bridge::BigInt as crate::baml_bridge::codec::FromDynamic>::from_dynamic(__r)?,
                        ::std::option::Option::Some(ref __n)
                            if *__n == <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#s).unwrap_or_default()
                    )
                },
                type_json: quote! {
                    crate::baml_bridge::serde_json::json!({ "kind": "literal", "value": #s, "bigint": true })
                },
            }
        }
    }
}

/// Flat Format v7 codecs of a recursive alias's newtype struct.
pub(crate) fn newtype_impls(
    name: &Name,
    ident: &proc_macro2::Ident,
    body: &Ty,
    ctx: &TyCtx<'_>,
) -> TokenStream {
    if check(&Ty::TypeAlias(name.clone()), ctx.analysis).is_err() {
        return TokenStream::new();
    }
    expanding(name, || {
        let encode_body = encode(body, &quote! { &self.0 }, ctx);
        let decode_body = decode(body, ctx);
        let baml_type_body = type_json(body, ctx.analysis);
        let Ok(rust_body) = crate::bridge3::ref_ty(body, ctx) else {
            return TokenStream::new();
        };
        let qn = library_name(name);
        quote! {
            impl crate::baml_bridge::codec::BamlType for #ident {
                fn baml_type() -> crate::baml_bridge::serde_json::Value {
                    #baml_type_body
                }

                fn realized_ty(
                    _linked: &crate::baml_bridge::Linked,
                ) -> crate::baml_bridge::RealizedTy {
                    crate::baml_bridge::RealizedTy::TypeAlias(
                        crate::baml_bridge::WireHead::new(0, ::std::option::Option::None, #qn),
                    )
                }

                fn matches_handle_ty(
                    __linked: &crate::baml_bridge::Linked,
                    __actual: &crate::baml_bridge::RealizedTy,
                ) -> ::core::primitive::bool {
                    <#rust_body as crate::baml_bridge::codec::BamlType>::matches_handle_ty(
                        __linked,
                        __actual,
                    )
                }

                fn matches_leaf_tag(__tag: ::core::primitive::u8) -> ::core::primitive::bool {
                    <#rust_body as crate::baml_bridge::codec::BamlType>::matches_leaf_tag(__tag)
                }

                fn matches_exact_leaf_tag(__tag: ::core::primitive::u8) -> ::core::primitive::bool {
                    <#rust_body as crate::baml_bridge::codec::BamlType>::matches_exact_leaf_tag(__tag)
                }
            }
            impl crate::baml_bridge::codec::Encode for #ident {
                fn encode(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                    if !__w.enter() {
                        return;
                    }
                    #encode_body
                    __w.leave();
                }
            }
            impl crate::baml_bridge::codec::Decode for #ident {
                fn decode(
                    __r: &mut crate::baml_bridge::Reader<'_>,
                ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                    ::std::result::Result::Ok(Self(#decode_body))
                }
            }
            impl crate::baml_bridge::codec::EncodeDynamic for #ident {
                fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                    <Self as crate::baml_bridge::codec::Encode>::encode(self, __w);
                }
            }
            impl crate::baml_bridge::codec::FromDynamic for #ident {
                fn from_dynamic(
                    __r: &mut crate::baml_bridge::Reader<'_>,
                ) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                    ::std::result::Result::Ok(
                        <#rust_body as crate::baml_bridge::codec::FromDynamic>::from_dynamic(__r)?.map(Self),
                    )
                }

                fn from_resolved_handle(
                    __linked: ::std::sync::Arc<crate::baml_bridge::Linked>,
                    __handle: crate::baml_bridge::Handle,
                    __kind: ::core::primitive::u8,
                    __rtid: ::core::primitive::u32,
                    __actual: ::std::sync::Arc<crate::baml_bridge::RealizedTy>,
                ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                    <#rust_body as crate::baml_bridge::codec::FromDynamic>::from_resolved_handle(
                        __linked,
                        __handle,
                        __kind,
                        __rtid,
                        __actual,
                    )
                    .map(Self)
                }
            }
        }
    })
}

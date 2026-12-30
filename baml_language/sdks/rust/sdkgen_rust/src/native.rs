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
    enum_variants: HashMap<Name, Vec<String>>,
    /// Classes that cross as a handle (`ClassCrossing::Opaque`).
    opaque: std::collections::HashSet<Name>,
    /// The type parameters of every generic class, in order.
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
                Some(baml_sdkgen_types::Symbol::Enum(_)) => true,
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

    fn add_function(&self, name: String, shape: String, local: bool) -> usize {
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
        Ty::Interface(..) => Err(unsupported("interfaces")),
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
        Ty::Enum(name) | Ty::EnumVariant(name, _) | Ty::Class(name, _) => {
            let _ = write!(out, "@{}", library_name(name));
        }
        Ty::Function {
            params,
            ret,
            throws,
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
            if is_expanding(name) {
                simple("unknown")
            } else if let Some(body) = analysis.recursive_body(name) {
                expanding(name, || type_json(body, analysis))
            } else {
                simple("unknown")
            }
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
        Ty::Class(..) | Ty::Enum(_) => {
            quote! { crate::baml_bridge::codec::Encode::encode(#place, __w); }
        }
        Ty::List(inner) => {
            let tj = type_json(ty, analysis);
            let item = encode(inner, &quote! { __item }, ctx);
            let place = recv(place);
            quote! {{
                let __tj = (#tj).to_string();
                __w.alloc_temp_typed(&__tj, |__w| {
                    __w.count(#place.len());
                    for __item in #place.iter() { #item }
                });
            }}
        }
        Ty::Map { key, value } => {
            let tj = type_json(ty, analysis);
            let k_enc = encode(key, &quote! { __key }, ctx);
            let v_enc = encode(value, &quote! { __value }, ctx);
            let place = recv(place);
            quote! {{
                let __tj = (#tj).to_string();
                __w.alloc_temp_typed(&__tj, |__w| {
                    __w.count(#place.len());
                    for (__key, __value) in #place.iter() {
                        #k_enc
                        #v_enc
                    }
                });
            }}
        }
        Ty::Tuple(items) => {
            let tj = type_json(ty, analysis);
            let count = items.len();
            let place = recv(place);
            let parts = items.iter().enumerate().map(|(i, item)| {
                let index = syn::Index::from(i);
                encode(item, &quote! { &#place.#index }, ctx)
            });
            quote! {{
                let __tj = (#tj).to_string();
                __w.alloc_temp_typed(&__tj, |__w| {
                    __w.count(#count);
                    #(#parts)*
                });
            }}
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
        Ty::Future(..) => quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); },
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
        Ty::TypeVar(_) | Ty::AssociatedTypeProjection { .. } | Ty::Class(..) | Ty::Enum(_) => {
            quote! { crate::baml_bridge::codec::Decode::decode(__r)? }
        }
        Ty::Function { .. } => quote! { crate::baml_bridge::BamlFunction::decode(__r)? },
        Ty::List(inner) => {
            let item = decode(inner, ctx);
            quote! {{
                let (__h, _) = crate::baml_bridge::handles::read_ref_handle_dynamic(
                    __r,
                    crate::baml_bridge::handle_kind::LIST,
                )?;
                let __bytes = __h.list_slice_bytes(0, ::core::primitive::u64::MAX).map_err(|_| {
                    crate::baml_bridge::DecodeError::WrongType {
                        expected: "list",
                        got: "unreadable list handle",
                    }
                })?;
                let mut __ir = crate::baml_bridge::Reader::new(&__bytes, __h.linked());
                let __n = __ir.count()?;
                let mut __items = ::std::vec::Vec::with_capacity(__ir.capacity(__n));
                for _ in 0..__n {
                    let __r = &mut __ir;
                    __items.push(#item);
                }
                __items
            }}
        }
        Ty::Map { key, value } => {
            let k_dec = decode(key, ctx);
            let v_dec = decode(value, ctx);
            quote! {{
                let (__h, _) = crate::baml_bridge::handles::read_ref_handle_dynamic(
                    __r,
                    crate::baml_bridge::handle_kind::MAP,
                )?;
                let __bytes = __h.map_entries_bytes().map_err(|_| {
                    crate::baml_bridge::DecodeError::WrongType {
                        expected: "map",
                        got: "unreadable map handle",
                    }
                })?;
                let mut __ir = crate::baml_bridge::Reader::new(&__bytes, __h.linked());
                let __n = __ir.count()?;
                let mut __map = crate::baml_bridge::Map::with_capacity(__ir.capacity(__n));
                for _ in 0..__n {
                    let __r = &mut __ir;
                    let __key = #k_dec;
                    let __val = #v_dec;
                    __map.insert(__key, __val);
                }
                __map
            }}
        }
        Ty::Tuple(items) => {
            let count = items.len();
            let parts = items.iter().map(|item| decode(item, ctx));
            quote! {{
                let (__h, _) = crate::baml_bridge::handles::read_ref_handle_dynamic(
                    __r,
                    crate::baml_bridge::handle_kind::TUPLE,
                )?;
                let __bytes = __h.tuple_elements_bytes().map_err(|_| {
                    crate::baml_bridge::DecodeError::WrongType {
                        expected: "tuple",
                        got: "unreadable tuple handle",
                    }
                })?;
                let mut __ir = crate::baml_bridge::Reader::new(&__bytes, __h.linked());
                let __n = __ir.count()?;
                if __n != #count {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                        expected: "tuple",
                        got: "wrong arity",
                    });
                }
                let __r = &mut __ir;
                (#(#parts,)*)
            }}
        }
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
        Ty::Future(..) => quote! { crate::baml_bridge::DecodeRef::decode_ref(__r)? },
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
        let rust = translate_ty::translate(ty, ctx).ok()?;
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
        | Ty::EnumVariant(..) => return from_dyn(ty),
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
        Ty::List(inner) => {
            let item = thrown(inner, ctx)?;
            quote! {{
                let __pos = __r.position();
                if let ::std::option::Option::Some(__h) =
                    crate::baml_bridge::handles::try_read_ref_handle_dynamic(
                        __r,
                        crate::baml_bridge::handle_kind::LIST,
                    )?
                {
                    let __bytes = __h.list_slice_bytes(0, ::core::primitive::u64::MAX).map_err(|_| {
                        crate::baml_bridge::DecodeError::WrongType {
                            expected: "list",
                            got: "unreadable list handle",
                        }
                    })?;
                    let mut __ir = crate::baml_bridge::Reader::new(&__bytes, __h.linked());
                    let __n = __ir.count()?;
                    let mut __items = ::std::vec::Vec::with_capacity(__ir.capacity(__n));
                    let mut __all = true;
                    for _ in 0..__n {
                        let __r = &mut __ir;
                        match #item {
                            ::std::option::Option::Some(__v) => __items.push(__v),
                            ::std::option::Option::None => { __all = false; break; }
                        }
                    }
                    if __all {
                        ::std::option::Option::Some(__items)
                    } else {
                        __r.seek(__pos);
                        ::std::option::Option::None
                    }
                } else {
                    ::std::option::Option::None
                }
            }}
        }
        Ty::Map { key, value } => {
            let k_read = thrown(key, ctx)?;
            let v_read = thrown(value, ctx)?;
            quote! {{
                let __pos = __r.position();
                if let ::std::option::Option::Some(__h) =
                    crate::baml_bridge::handles::try_read_ref_handle_dynamic(
                        __r,
                        crate::baml_bridge::handle_kind::MAP,
                    )?
                {
                    let __bytes = __h.map_entries_bytes().map_err(|_| {
                        crate::baml_bridge::DecodeError::WrongType {
                            expected: "map",
                            got: "unreadable map handle",
                        }
                    })?;
                    let mut __ir = crate::baml_bridge::Reader::new(&__bytes, __h.linked());
                    let __n = __ir.count()?;
                    let mut __map = crate::baml_bridge::Map::with_capacity(__ir.capacity(__n));
                    let mut __all = true;
                    for _ in 0..__n {
                        let __r = &mut __ir;
                        let __k = #k_read;
                        let __v = #v_read;
                        match (__k, __v) {
                            (::std::option::Option::Some(__k), ::std::option::Option::Some(__v)) => {
                                __map.insert(__k, __v);
                            }
                            _ => { __all = false; break; }
                        }
                    }
                    if __all {
                        ::std::option::Option::Some(__map)
                    } else {
                        __r.seek(__pos);
                        ::std::option::Option::None
                    }
                } else {
                    ::std::option::Option::None
                }
            }}
        }
        Ty::Tuple(items) => {
            let count = items.len();
            let reads = items
                .iter()
                .map(|item| thrown(item, ctx))
                .collect::<Option<Vec<_>>>()?;
            let parts: Vec<_> = (0..count).map(|i| quote::format_ident!("__t{i}")).collect();
            let values: Vec<_> = (0..count).map(|i| quote::format_ident!("__v{i}")).collect();
            quote! {{
                let __pos = __r.position();
                if let ::std::option::Option::Some(__h) =
                    crate::baml_bridge::handles::try_read_ref_handle_dynamic(
                        __r,
                        crate::baml_bridge::handle_kind::TUPLE,
                    )?
                {
                    let __bytes = __h.tuple_elements_bytes().map_err(|_| {
                        crate::baml_bridge::DecodeError::WrongType {
                            expected: "tuple",
                            got: "unreadable tuple handle",
                        }
                    })?;
                    let mut __ir = crate::baml_bridge::Reader::new(&__bytes, __h.linked());
                    if __ir.count()? == #count {
                        let mut __all = true;
                        #(
                            let #parts = if __all {
                                let __r = &mut __ir;
                                let __read = #reads;
                                __all = __read.is_some();
                                __read
                            } else {
                                ::std::option::Option::None
                            };
                        )*
                        if __all {
                            match (#(#parts,)*) {
                                (#(::std::option::Option::Some(#values),)*) => {
                                    ::std::option::Option::Some((#(#values,)*))
                                }
                                _ => ::std::option::Option::None,
                            }
                        } else {
                            __r.seek(__pos);
                            ::std::option::Option::None
                        }
                    } else {
                        __r.seek(__pos);
                        ::std::option::Option::None
                    }
                } else {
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
                        crate::bridge3::union_trial_priority(&union_enum.arms[idx].kind, analysis)
                    });
                    let tries = trial_indices.iter().filter_map(|&idx| {
                        let arm = &union_enum.arms[idx];
                        let variant = idents::ident(&arm.variant);
                        Some(match &arm.kind {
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
                        })
                    });
                    let path = union_path(union_enum, ctx);
                    quote! {{
                        let __start = __r.position();
                        #[allow(clippy::never_loop)]
                        loop {
                            #(#tries)*
                            __r.seek(__start);
                            break ::std::option::Option::None::<#path>;
                        }
                    }}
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

/// Flat Format v7 codec impls of a class crossing by its fields.
pub(crate) fn class_impls(
    name: &Name,
    properties: &[ClassProperty],
    field_ctx: &TyCtx<'_>,
) -> TokenStream {
    let analysis = field_ctx.analysis;
    let ident = idents::ident(analysis.names.type_name(name));
    let k = analysis.native.type_number(name);
    let qualified = library_name(name);
    let field_count = properties.len();
    let params: Vec<proc_macro2::Ident> = analysis
        .native
        .class_params(name)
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
    let type_args = params
        .iter()
        .map(|p| quote! { <#p as crate::baml_bridge::codec::BamlType>::baml_type() });
    let mut encodes = Vec::new();
    let mut decodes = Vec::new();
    for prop in properties {
        let field = idents::ident(analysis.names.field(name, &prop.name));
        let translated_str = translate_ty::translate(&prop.ty, field_ctx)
            .map(|ty| ty.to_string())
            .unwrap_or_default();
        let boxed = translated_str.starts_with(":: std :: boxed :: Box <");
        let opt_boxed =
            translated_str.starts_with(":: std :: option :: Option < :: std :: boxed :: Box <");
        if boxed {
            encodes.push(encode(&prop.ty, &quote! { &*self.#field }, field_ctx));
            let value = decode(&prop.ty, field_ctx);
            decodes.push(quote! { #field: ::std::boxed::Box::new(#value) });
        } else if opt_boxed {
            // `Option<Box<T>>`: unwrap the Option<&Box<T>> into Option<&T> via as_deref()
            let inner_ty = match resolve(&prop.ty, analysis) {
                Ty::Union(items) => unions::strip_null(items).0.into_iter().next(),
                _ => None,
            };
            if let Some(inner_ty) = inner_ty {
                let inner_enc = encode(&inner_ty, &quote! { __some }, field_ctx);
                let inner_dec = decode(&inner_ty, field_ctx);
                encodes.push(quote! {
                    match self.#field.as_deref() {
                        ::std::option::Option::Some(__some) => { #inner_enc }
                        ::std::option::Option::None => __w.slot_null(),
                    }
                });
                decodes.push(quote! {
                    #field: {
                        let __pos = __r.position();
                        if __r.u8()? == crate::baml_bridge::tag::NULL {
                            ::std::option::Option::None
                        } else {
                            __r.seek(__pos);
                            ::std::option::Option::Some(::std::boxed::Box::new(#inner_dec))
                        }
                    }
                });
            } else {
                encodes.push(encode(&prop.ty, &quote! { &self.#field }, field_ctx));
                let value = decode(&prop.ty, field_ctx);
                decodes.push(quote! { #field: #value });
            }
        } else {
            encodes.push(encode(&prop.ty, &quote! { &self.#field }, field_ctx));
            let value = decode(&prop.ty, field_ctx);
            decodes.push(quote! { #field: #value });
        }
    }
    let alloc_encode = if params.is_empty() {
        quote! {
            let __id = __w.type_id(#k);
            __w.alloc_temp_instance(__id, |__w| {
                self.__baml_encode_field_slots(__w);
            });
        }
    } else {
        quote! {
            let __tj = <Self as crate::baml_bridge::codec::BamlType>::baml_type().to_string();
            __w.alloc_temp_typed(&__tj, |__w| {
                self.__baml_encode_field_slots(__w);
            });
        }
    };
    quote! {
        impl #impl_generics #ident #ty_generics {
            #[doc(hidden)]
            #[allow(unused_variables)]
            pub fn __baml_encode_field_slots(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.count(#field_count);
                #(#encodes)*
            }
        }

        impl #impl_generics crate::baml_bridge::codec::BamlType for #ident #ty_generics {
            fn baml_type() -> crate::baml_bridge::serde_json::Value {
                crate::baml_bridge::named_type("class", #qualified, ::std::vec![#(#type_args),*])
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Encode for #ident #ty_generics {
            fn encode(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                #alloc_encode
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Decode for #ident #ty_generics {
            #[allow(unused_variables)]
            fn decode(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                crate::baml_bridge::decode_instance_handle(__r, #k, #qualified, |__r| {
                    ::std::result::Result::Ok(Self { #(#decodes,)* })
                })
            }
        }

        impl #impl_generics crate::baml_bridge::codec::EncodeDynamic for #ident #ty_generics {
            fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                <Self as crate::baml_bridge::codec::Encode>::encode(self, __w);
            }
        }

        impl #impl_generics crate::baml_bridge::codec::FromDynamic for #ident #ty_generics {
            fn from_dynamic(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __start = __r.position();
                if __r.u8()? == crate::baml_bridge::tag::REF_HANDLE {
                    let _id = __r.u64()?;
                    let __kind = __r.u8()?;
                    let __type_id = __r.u32()?;
                    if __kind == crate::baml_bridge::handle_kind::INSTANCE && __r.is_type(__type_id, #k)? {
                        __r.seek(__start);
                        return <Self as crate::baml_bridge::codec::Decode>::decode(__r)
                            .map(::std::option::Option::Some);
                    }
                }
                __r.seek(__start);
                ::std::result::Result::Ok(::std::option::Option::None)
            }
        }
    }
}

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
    let out = quote! {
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
                let __type_id = __r.u32()?;
                if !__r.is_type(__type_id, #k)? {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::FqnMismatch {
                        expected: #qualified,
                        got: __r.type_name(__type_id).unwrap_or("?").to_string(),
                    });
                }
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
                    let __type_id = __r.u32()?;
                    if __r.is_type(__type_id, #k)? {
                        return __r.adopt_handle(__id_pos, __id).map(|h| ::std::option::Option::Some(Self(h)));
                    }
                }
                __r.seek(__pos);
                ::std::result::Result::Ok(::std::option::Option::None)
            }
        }
    };
    let ref_impls = crate::bridge3::emit_opaque_ref_impls(name, analysis);
    quote! { #out #ref_impls }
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
    let member_types: Vec<TokenStream> = union_enum
        .arms
        .iter()
        .map(|arm| match &arm.kind {
            UnionArmKind::Payload(ty) => type_json(ty, analysis),
            UnionArmKind::Literal(literal) => literal_codec(literal).type_json,
        })
        .collect();
    let written_member_types: Vec<&TokenStream> = union_enum
        .trial_order
        .iter()
        .filter_map(|&index| member_types.get(index))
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

    let mut trial_indices = union_enum.trial_order.clone();
    trial_indices.sort_by_key(|&idx| {
        crate::bridge3::union_trial_priority(&union_enum.arms[idx].kind, analysis)
    });
    let mut from_dyn_trials = Vec::new();
    for &idx in &trial_indices {
        let arm = &union_enum.arms[idx];
        let variant = idents::ident(&arm.variant);
        match &arm.kind {
            UnionArmKind::Payload(ty) => {
                if let Some(read) = thrown(ty, ctx) {
                    from_dyn_trials.push(quote! {
                        __r.seek(__start);
                        if let ::std::option::Option::Some(__value) = #read {
                            return ::std::result::Result::Ok(::std::option::Option::Some(Self::#variant(__value)));
                        }
                    });
                } else {
                    let dec = decode(ty, ctx);
                    from_dyn_trials.push(quote! {
                        __r.seek(__start);
                        if let ::std::result::Result::Ok(__value) = (|| -> ::std::result::Result<_, crate::baml_bridge::DecodeError> {
                            ::std::result::Result::Ok(#dec)
                        })() {
                            return ::std::result::Result::Ok(::std::option::Option::Some(Self::#variant(__value)));
                        }
                    });
                }
            }
            UnionArmKind::Literal(lit) => {
                let LiteralCodec { read_is, .. } = literal_codec(lit);
                from_dyn_trials.push(quote! {
                    __r.seek(__start);
                    if #read_is {
                        return ::std::result::Result::Ok(::std::option::Option::Some(Self::#variant));
                    }
                });
            }
        }
    }

    quote! {
        impl #impl_generics crate::baml_bridge::codec::BamlType for #ident #ty_generics {
            fn baml_type() -> crate::baml_bridge::serde_json::Value {
                crate::baml_bridge::union_type(::std::vec![#(#written_member_types),*])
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
            fn from_dynamic(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __start = __r.position();
                #(#from_dyn_trials)*
                __r.seek(__start);
                ::std::result::Result::Ok(::std::option::Option::None)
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
    receiver: Option<&(&Name, TokenStream, bool)>,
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
        .map(|(class, _, _)| Ty::Class((*class).clone(), Box::new([])));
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
    if let Some((_, value, is_ref_handle)) = &receiver {
        if *is_ref_handle {
            writes.push(quote! {
                crate::baml_bridge::EncodeMixed::encode_mixed(#value, __w);
            });
        } else {
            writes.push(quote! {
                crate::baml_bridge::codec::Encode::encode(#value, __w);
            });
        }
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
            AbiInfo, BigIntArg, BigIntRef, BytesArg, BytesRef, FnRef, FutureRef, HandleError,
            ListRef, MapRef, MaybeArg, RefObject, StringArg, StringRef, TupleRef, WeakRef,
        };
        pub type BamlError<E = ::core::convert::Infallible> = crate::baml_bridge::Error<E>;
        #[allow(dead_code, unused_imports, clippy::all)]
        pub mod baml_bridge;

        impl crate::baml_bridge::StringRef {
            /// Allocates a live BAML string on `bex2_heap` from a Rust string.
            pub fn from_rust(
                value: impl ::core::convert::AsRef<::core::primitive::str>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                Self::alloc_in(__lib.linked(), value.as_ref())
                    .map_err(::std::convert::From::from)
            }
        }

        impl crate::baml_bridge::BytesRef {
            /// Allocates a live BAML `uint8array` buffer on `bex2_heap` from a Rust byte slice.
            pub fn from_rust(
                value: impl ::core::convert::AsRef<[::core::primitive::u8]>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                Self::alloc_in(__lib.linked(), value.as_ref())
                    .map_err(::std::convert::From::from)
            }
        }

        impl crate::baml_bridge::BigIntRef {
            /// Allocates a live BAML `bigint` on `bex2_heap` from a Rust `BigInt`.
            pub fn from_rust(
                value: impl ::core::borrow::Borrow<crate::baml_bridge::BigInt>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                Self::alloc_in(__lib.linked(), value.borrow())
                    .map_err(::std::convert::From::from)
            }
        }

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
    } = ty
    else {
        return Err("not a function type".to_string());
    };
    for (i, p) in params.iter().enumerate() {
        if matches!(
            p.mode,
            baml_sdkgen_types::CodegenFunctionParamMode::Optional
        ) {
            return Err(format!(
                "the function type has an optional parameter `{}` (named and optional \
                 parameters of a function value do not compile natively)",
                p.name
                    .as_ref()
                    .map_or_else(|| i.to_string(), ToString::to_string)
            ));
        }
        check(&p.ty, analysis)
            .map_err(|u| format!("parameter {i} of the function type: {}", u.reason))?;
        if holds_function(&p.ty, analysis) {
            return Err(format!(
                "parameter {i} of the function type holds a function value (the library takes \
                 a host function only when its type is exact)"
            ));
        }
    }
    check(ret, analysis).map_err(|u| format!("the function type's result: {}", u.reason))?;
    if holds_function(ret, analysis) {
        return Err(
            "the function type's result holds a function value (the library calls a \
                    function value only when its type is exact)"
                .to_string(),
        );
    }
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

fn holds_function(ty: &Ty, analysis: &Analysis) -> bool {
    fn walk(ty: &Ty, analysis: &Analysis, seen: &mut std::collections::HashSet<Name>) -> bool {
        match resolve(ty, analysis) {
            Ty::Function { .. } => true,
            Ty::Class(name, args) => {
                args.iter().any(|a| walk(a, analysis, seen))
                    || (seen.insert(name.clone())
                        && analysis
                            .native
                            .class_fields
                            .get(name)
                            .is_some_and(|fields| {
                                fields.iter().any(|f| walk(&f.ty, analysis, seen))
                            }))
            }
            other => baml_sdkgen_types::any_type_child(other, |child| walk(child, analysis, seen)),
        }
    }
    walk(ty, analysis, &mut std::collections::HashSet::new())
}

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
        let Ok(rust_body) = translate_ty::translate(body, ctx) else {
            return TokenStream::new();
        };
        quote! {
            impl crate::baml_bridge::codec::BamlType for #ident {
                fn baml_type() -> crate::baml_bridge::serde_json::Value {
                    #baml_type_body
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
            }
            impl crate::baml_bridge::SnapshotType for #ident {
                type Value = Self;
                fn snapshot_with(
                    &self,
                    _: &mut ::std::collections::HashSet<::core::primitive::u64>,
                ) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                    ::std::result::Result::Ok(::std::clone::Clone::clone(self))
                }
            }
            impl crate::baml_bridge::DecodeRef for #ident {
                fn decode_ref(
                    __r: &mut crate::baml_bridge::Reader<'_>,
                ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                    <Self as crate::baml_bridge::codec::Decode>::decode(__r)
                }
            }
            impl crate::baml_bridge::EncodeMixed for #ident {
                fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                    <Self as crate::baml_bridge::codec::Encode>::encode(self, __w);
                }
            }
            impl crate::baml_bridge::EncodeMixed for &#ident {
                fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                    <#ident as crate::baml_bridge::codec::Encode>::encode(*self, __w);
                }
            }
        }
    })
}

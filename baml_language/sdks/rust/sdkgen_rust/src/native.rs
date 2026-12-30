//! The native back end (`backend = "native"`): codecs and function bodies
//! for a generated SDK that calls a BAML program compiled with
//! `baml pack --native --shared`.
//!
//! Everything a user sees is shared with the bridge back end: names, structs,
//! enums, unions, constructors, docs, the module tree, the skip logic. What
//! differs is emitted here:
//!
//! - per class, enum and union: `Encode` / `Decode` (the typed form of the
//!   library's byte format) and `EncodeDynamic` (the self-describing form a
//!   union member is sent in), as straight-line code over the runtime's
//!   `Writer` and `Reader`;
//! - per function: a body that encodes the arguments, calls the library
//!   (`call_sync` on the calling thread, or `call` for the async twin), and
//!   decodes the result or the thrown value;
//! - `_native.rs`: the function and type tables the runtime links to the
//!   library's ids at load time, with each function's signature shape.
//!
//! The runtime crate is `baml_native`, which the generated manifest names
//! `baml_bridge`, so every `crate::baml_bridge::…` path below resolves to it.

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
/// class (a `rust class`) only. Its fields cannot be read; the SDK holds
/// the handle. Every other class crosses by its fields, underscore fields
/// included.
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
    /// alias's references to itself, inside its own expansion, as
    /// `unknown`, so there they cross self-describing (and their shape is
    /// `unknown`).
    static SELF_ALIASES: RefCell<Vec<Name>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f` with the recursive alias `name` being expanded.
fn expanding<T>(name: &Name, f: impl FnOnce() -> T) -> T {
    SELF_ALIASES.with(|aliases| aliases.borrow_mut().push(name.clone()));
    let out = f();
    SELF_ALIASES.with(|aliases| aliases.borrow_mut().pop());
    out
}

/// Whether the recursive alias `name` is being expanded (a reference to it
/// is then a self-reference).
fn is_expanding(name: &Name) -> bool {
    SELF_ALIASES.with(|aliases| aliases.borrow().contains(name))
}

/// Whether the body of the recursive alias `name` reaches another
/// recursive alias: the library describes each alias of such a cycle
/// differently depending on where its expansion starts, which one Rust type
/// per alias cannot follow.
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

/// Whether `ty` is `baml.json.json` (directly or through user aliases):
/// `baml_bridge::Json`, with its own codecs (`baml_native::json`).
fn is_json(ty: &Ty, analysis: &Analysis) -> bool {
    matches!(resolve(ty, analysis), Ty::TypeAlias(name) if translate_ty::is_canonical_json(name))
}

/// The shape of a `json` position as the library describes it: the alias
/// unrolled one level, its self-references `unknown`, its members in the
/// canonical order (`baml_native::json` reads the member numbers so).
const JSON_SHAPE: &str = "<bool|int|float|string|bigint|unknown[]|map<string,unknown>>?";

/// Whether a type can cross on the native back end.
pub(crate) fn check(ty: &Ty, analysis: &Analysis) -> Result<(), Unsupported> {
    check_in(ty, analysis, &mut std::collections::HashSet::new())
}

/// [`check`], through the fields of the classes a type reaches (each once),
/// so a union or function that reaches a class the library cannot carry is
/// skipped too, and never gets codecs that would not compile.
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
            // The runtime's own types: a host value, and the host error BAML
            // makes from a callback's exception.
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
            // A handle: nothing of it is read.
            if native_opaque(name, analysis) {
                return Ok(());
            }
            if !analysis.is_emitted(name) {
                return Err(unsupported(format!("`{name}` is skipped")));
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
        // An alias left unresolved here was skipped (a recursive alias is
        // skipped too, with its own warning): say so, not why.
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
        // A function value inside another value: its handle, callable from
        // the host (`BamlFunction::call`) and sent back as itself.
        Ty::Function { .. } => exact_function(ty, false, analysis).map_err(unsupported),
        Ty::Future(val, throws) => {
            check_in(val, analysis, seen)?;
            if !matches!(throws.as_ref(), Ty::Never) {
                check_in(throws, analysis, seen)?;
            }
            Ok(())
        }
        Ty::Interface(name, args, _)
            if args.is_empty() && analysis.interface_refs.contains_key(name) =>
        {
            Ok(())
        }
        Ty::Interface(..) => Err(unsupported("interfaces")),
        // A type parameter of a generic function or class: the library
        // instantiates the function with the Rust type the caller gives it.
        Ty::TypeVar(_) => Ok(()),
        Ty::Type | Ty::Resource | Ty::PromptAst | Ty::Never => {
            Err(unsupported(format!("`{ty}` needs a handle")))
        }
    }
}

// ───────────── shapes ─────────────

thread_local! {
    /// The type parameters in scope while a shape is written (a generic
    /// function's, class parameters first; a generic class's): a type
    /// parameter is spelled `$i`, its position, as the library numbers them.
    static SHAPE_PARAMS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f` with `params` as the type parameters shapes name.
fn with_shape_params<R>(params: &[String], f: impl FnOnce() -> R) -> R {
    let saved = SHAPE_PARAMS.with(|p| std::mem::replace(&mut *p.borrow_mut(), params.to_vec()));
    let out = f();
    SHAPE_PARAMS.with(|p| *p.borrow_mut() = saved);
    out
}

/// The signature shape the runtime compares with the library's `describe`
/// at load time (see `baml_native::library::shape`, which writes the same
/// grammar from the library's side).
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

/// A class's or enum's own shape, checked against the library at load:
/// the fields with their names and types, or the variants in order.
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

/// A literal as both shape writers spell it: a string in Rust's `Debug`
/// form, a number or a bool as written.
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

/// The members of a union, flat, as the library lists them: `null`
/// stripped, a member that is itself a union (through an alias, nullable or
/// not) replaced by its own members, recursively, and a member that repeats
/// an earlier one dropped. `type AB = A | B; AB | C` is `A | B | C`,
/// `type OIS = (int | string)?; OIS | bool` is `int | string | bool`, and
/// `type A1 = int | bool; A1 | bool` is `int | bool`.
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

/// Sorts union members into the canonical order the library numbers them
/// in (rule 9), with the recursive aliases being expanded as `unknown`.
fn canonical_sort<'t, T>(members: &mut [T], ty_of: impl Fn(&T) -> &'t Ty, analysis: &Analysis) {
    let namer = analysis.union_namer();
    let stack: Vec<Name> = SELF_ALIASES.with(|aliases| aliases.borrow().clone());
    members.sort_by_cached_key(|member| {
        namer.describe(&namer.canonical(ty_of(member)), &mut stack.clone())
    });
}

/// What makes two union members the same type for the library: its shape,
/// with aliases looked through (an enum variant is its enum's type there).
pub(crate) fn shape_of_ty(ty: &Ty, analysis: &Analysis) -> String {
    member_key(ty, analysis)
}

fn member_key(ty: &Ty, analysis: &Analysis) -> String {
    let mut out = String::new();
    write_shape(&mut out, ty, analysis);
    out
}

/// Whether a union admits `null`: a `null` member, or a member that is a
/// nullable union (through an alias).
pub(crate) fn union_has_null(items: &[Ty], analysis: &Analysis) -> bool {
    items.iter().any(|item| match resolve(item, analysis) {
        Ty::Null => true,
        Ty::Union(inner) => union_has_null(inner, analysis),
        _ => false,
    })
}

/// Whether a union member is a nullable union behind an alias (`OIS` in
/// `OIS | bool`): its Rust payload is an `Option`, and the union carries
/// its own presence byte.
fn nullable_member(ty: &Ty, analysis: &Analysis) -> bool {
    !matches!(ty, Ty::Null)
        && matches!(resolve(ty, analysis), Ty::Union(inner) if union_has_null(inner, analysis))
}

/// Whether a nullable member's Rust payload is an `Option`: its union has
/// `null` itself (`type OIS = (int | string)?`). A union whose null sits in
/// one of its own members (`type N = int?; type M = N | C0`) is the enum
/// `NOrC0`, whose null is `N(None)`.
fn option_payload(ty: &Ty, analysis: &Analysis) -> bool {
    matches!(resolve(ty, analysis), Ty::Union(inner) if unions::strip_null(inner).1)
}

/// A function type's throws: `never`, `unknown` for one written without a
/// `throws` clause (its effect parameter), or a type.
fn write_throws_shape(out: &mut String, throws: &Ty, analysis: &Analysis) {
    match throws {
        Ty::Never => out.push_str("never"),
        // A type parameter in scope (`throws E` with `E` the function's):
        // its position, as anywhere else.
        Ty::TypeVar(v) if SHAPE_PARAMS.with(|p| p.borrow().iter().any(|n| n == v.as_str())) => {
            write_shape(out, throws, analysis);
        }
        // A function type without `throws` has an effect parameter (renamed
        // for Rust, `FError`), which is no type parameter of the binding.
        Ty::TypeVar(_) => out.push_str("unknown"),
        other => write_shape(out, other, analysis),
    }
}

/// Classes and enums are spelled by name (`@Name`): their bodies have their
/// own shapes ([`type_shape`]), checked per type.
fn write_shape(out: &mut String, ty: &Ty, analysis: &Analysis) {
    match resolve(ty, analysis) {
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => out.push_str(JSON_SHAPE),
        // A recursive alias is its body, its references to itself
        // `unknown`.
        Ty::TypeAlias(name) if analysis.is_recursive_alias(name) => {
            if is_expanding(name) {
                out.push_str("unknown");
            } else if let Some(body) = analysis.recursive_body(name) {
                expanding(name, || write_shape(out, body, analysis));
            }
        }
        // `json?` is `json`: the library folds the null in.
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
        // An instantiated generic class: `@Name<A,B>`.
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
        // `T.Item`: the type parameter's position and the associated type
        // (`$0.Item`). The library's template says `erased` there.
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
        // A type parameter: its position in the scope (`$0`).
        Ty::TypeVar(v) => {
            match SHAPE_PARAMS.with(|p| p.borrow().iter().position(|n| n == v.as_str())) {
                Some(i) => {
                    let _ = write!(out, "${i}");
                }
                // A callback's error type (an effect parameter): its own
                // name, as before generics (never compared with the library).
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
        Ty::Interface(..) => {
            out.push_str("unknown");
        }
        other => {
            let _ = write!(out, "!{other}");
        }
    }
}

/// An expression building `ty`'s type as `describe` writes it (classes and
/// enums by qualified name; a type parameter `T` from `T::baml_type()`):
/// what a generic function is instantiated with.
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
        // As the library describes a recursive alias: one level unrolled,
        // its self-references `unknown`.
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
        // Not a type a generic function can be instantiated with: the
        // library refuses it by name.
        other => {
            let kind = format!("{other}");
            quote! { crate::baml_bridge::serde_json::json!({ "kind": #kind }) }
        }
    }
}

// ───────────── codecs ─────────────

/// The value `place` (a `&T` expression) points to, for a `Copy` scalar:
/// `&self.x` becomes `self.x`, anything else `*place`.
fn deref(place: &TokenStream) -> TokenStream {
    let mut tokens = place.clone().into_iter();
    match tokens.next() {
        Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == '&' => tokens.collect(),
        _ => quote! { *#place },
    }
}

/// `place` as a method receiver: a leading `&` dropped (method calls borrow
/// on their own), parenthesized unless it is then a plain path.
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

/// The typed form, host → library, of `place` (an expression of type `&T`).
pub(crate) fn encode_value(ty: &Ty, place: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    encode(ty, place, ctx)
}

pub(crate) fn encode(ty: &Ty, place: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let v = deref(place);
    match resolve(ty, analysis) {
        Ty::Int => quote! { __w.i64(#v); },
        Ty::Float => quote! { __w.f64(#v); },
        Ty::Bool => quote! { __w.bool(#v); },
        Ty::String => quote! { __w.str(#place); },
        Ty::Uint8Array => quote! { __w.bytes(#place); },
        Ty::Bigint => quote! { __w.bigint(#place); },
        Ty::Null => quote! { let _ = #place; },
        // A literal crosses as nothing (the type says the value), so the
        // value the caller put in its Rust field is checked here instead of
        // being replaced silently.
        Ty::Literal(lit, ..) => {
            let expected = literal_shape(lit);
            match lit {
                baml_base::Literal::String(s) => {
                    let s = s.as_str();
                    quote! {
                        if ::std::convert::AsRef::<::core::primitive::str>::as_ref(#place) != #s { __w.invalid(#expected); }
                    }
                }
                baml_base::Literal::Int(i) => quote! { if #v != #i { __w.invalid(#expected); } },
                baml_base::Literal::Bool(b) => quote! { if #v != #b { __w.invalid(#expected); } },
                // A bigint literal crosses as a plain `bigint` (the library does
                // not carry its value yet), so its value is written too.
                baml_base::Literal::Bigint(_) => {
                    let value = literal(lit);
                    quote! {
                        if #v != #value { __w.invalid(#expected); }
                        __w.bigint(#place);
                    }
                }
                baml_base::Literal::Float(s) => match s.parse::<f64>() {
                    Ok(lit_f) => quote! {
                        #[allow(clippy::float_cmp)]
                        if #v != #lit_f { __w.invalid(#expected); }
                    },
                    Err(_) => quote! { let _ = #place; },
                },
            }
        }
        Ty::Unknown => quote! { crate::baml_bridge::encode_dynamic(#place, __w); },
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => {
            quote! { crate::baml_bridge::encode_json(#place, __w); }
        }
        // A recursive alias: its own codecs, except a self-reference, which
        // crosses self-describing.
        Ty::TypeAlias(name) if analysis.is_recursive_alias(name) => {
            if is_expanding(name) {
                plain_encode(name, place, ctx)
            } else {
                quote! { crate::baml_bridge::codec::Encode::encode(#place, __w); }
            }
        }
        Ty::TypeVar(_) | Ty::AssociatedTypeProjection { .. } => {
            quote! { crate::baml_bridge::codec::Encode::encode(#place, __w); }
        }
        // A function value inside a value: its handle (kind 0), or the
        // host's own closure registered as a host function (kind 1).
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
        Ty::List(inner) => match resolve(inner, analysis) {
            Ty::Int => quote! { __w.i64_slice(#place); },
            Ty::Float => quote! { __w.f64_slice(#place); },
            Ty::Bool => quote! { __w.bool_slice(#place); },
            _ => {
                let item = encode(inner, &quote! { __item }, ctx);
                let place = recv(place);
                quote! {
                    __w.count(#place.len());
                    for __item in #place.iter() { #item }
                }
            }
        },
        Ty::Map { value, .. } => {
            let item = encode(value, &quote! { __value }, ctx);
            let place = recv(place);
            quote! {
                __w.count(#place.len());
                for (__key, __value) in #place.iter() { __w.str(__key); #item }
            }
        }
        Ty::Tuple(items) => {
            let parts = items.iter().enumerate().map(|(i, item)| {
                let index = syn::Index::from(i);
                let place = recv(place);
                encode(item, &quote! { &#place.#index }, ctx)
            });
            quote! { #(#parts)* }
        }
        Ty::Union(items) => {
            let (arms, had_null) = unions::strip_null(items);
            match (arms.as_slice(), had_null) {
                ([], _) => quote! { let _ = #place; },
                // `T?` with `T` a type parameter: `Option<T>`'s impl, which
                // writes one presence byte however nullable `T` itself is.
                ([only], true) if matches!(resolve(only, analysis), Ty::TypeVar(_)) => {
                    quote! { crate::baml_bridge::codec::Encode::encode(#place, __w); }
                }
                // `json?`: `json` carries the presence byte (`None` and
                // `Some(Json::Null)` are both null).
                ([only], true) if is_json(only, analysis) => quote! {
                    match #place {
                        ::std::option::Option::Some(__some) => crate::baml_bridge::encode_json(__some, __w),
                        ::std::option::Option::None => __w.bool(false),
                    }
                },
                // `T?` where `T` is itself a nullable union: `T` carries the
                // presence byte (`None` and `Some(None)` are both null).
                ([only], true) if nullable_member(only, analysis) => {
                    let inner = encode(only, &quote! { __some }, ctx);
                    quote! {
                        match #place {
                            ::std::option::Option::Some(__some) => { #inner }
                            ::std::option::Option::None => __w.bool(false),
                        }
                    }
                }
                // `T?`: a presence byte, then `T`.
                ([only], true) => {
                    let inner = encode(only, &quote! { __some }, ctx);
                    quote! {
                        match #place {
                            ::std::option::Option::Some(__some) => { __w.bool(true); #inner }
                            ::std::option::Option::None => __w.bool(false),
                        }
                    }
                }
                ([only], false) => encode(only, place, ctx),
                // A union is self-describing from host to library (a union
                // with a nullable member writes its own presence byte first).
                (_, false) => quote! { crate::baml_bridge::codec::Encode::encode(#place, __w); },
                (_, true) => quote! {
                    match #place {
                        ::std::option::Option::Some(__some) => {
                            crate::baml_bridge::codec::Union::encode_present(__some, __w);
                        }
                        ::std::option::Option::None => __w.bool(false),
                    }
                },
            }
        }
        Ty::Future(..) | Ty::Interface(..) => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        other => panic!("native back end: no encoder for `{other}` (checked before emitting)"),
    }
}

/// The typed form, library → host: an expression of the Rust type of `ty`
/// that reads from `r` (inside a function returning `Result<_, DecodeError>`).
pub(crate) fn decode(ty: &Ty, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let expr = match resolve(ty, analysis) {
        Ty::Int => quote! { __r.i64()? },
        Ty::Float => quote! { __r.f64()? },
        Ty::Bool => quote! { __r.bool()? },
        Ty::String => quote! { __r.string()? },
        Ty::Uint8Array => quote! { __r.bytes()? },
        Ty::Bigint => quote! { __r.bigint()? },
        Ty::Null => quote! { () },
        // The library does not carry a bigint literal's value yet: check it.
        Ty::Literal(lit @ baml_base::Literal::Bigint(_), ..) => {
            let value = literal(lit);
            let expected = literal_shape(lit);
            quote! {{
                let __value = __r.bigint()?;
                if __value != #value {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                        expected: #expected,
                        got: "another bigint",
                    });
                }
                __value
            }}
        }
        // A variant type (`Color.Red`): the library describes the enum, so
        // the variant is checked here.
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
        Ty::Literal(lit, ..) => literal(lit),
        Ty::Unknown => quote! { crate::baml_bridge::decode_dynamic(__r)? },
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => {
            quote! { crate::baml_bridge::decode_json(__r)? }
        }
        Ty::TypeAlias(name) if analysis.is_recursive_alias(name) => {
            if is_expanding(name) {
                let path = translate_ty::type_path(name, analysis);
                let what = format!("a value of the recursive alias `{}`", library_name(name));
                quote! {
                    match <#path as crate::baml_bridge::codec::FromDynamic>::from_dynamic(__r)? {
                        ::std::option::Option::Some(__value) => __value,
                        ::std::option::Option::None => {
                            return ::std::result::Result::Err(crate::baml_bridge::DecodeError::TypeMismatch {
                                reason: ::std::string::String::from(#what),
                            });
                        }
                    }
                }
            } else {
                quote! { crate::baml_bridge::codec::Decode::decode(__r)? }
            }
        }
        Ty::TypeVar(_) | Ty::AssociatedTypeProjection { .. } => {
            quote! { crate::baml_bridge::codec::Decode::decode(__r)? }
        }
        Ty::Class(..) | Ty::Enum(_) => {
            quote! { crate::baml_bridge::codec::Decode::decode(__r)? }
        }
        // A function value BAML returned: its handle.
        Ty::Function { .. } => quote! { crate::baml_bridge::BamlFunction::decode(__r)? },
        Ty::List(inner) => match resolve(inner, analysis) {
            Ty::Int => quote! { __r.i64_vec()? },
            Ty::Float => quote! { __r.f64_vec()? },
            Ty::Bool => quote! { __r.bool_vec()? },
            _ => {
                let item = decode(inner, ctx);
                quote! {{
                    let __n = __r.count()?;
                    let mut __items = ::std::vec::Vec::with_capacity(__r.capacity(__n));
                    for _ in 0..__n { __items.push(#item); }
                    __items
                }}
            }
        },
        Ty::Map { value, .. } => {
            let item = decode(value, ctx);
            quote! {{
                let __n = __r.count()?;
                let mut __map = crate::baml_bridge::Map::with_capacity(__r.capacity(__n));
                for _ in 0..__n {
                    let __key = __r.string()?;
                    let __value = #item;
                    __map.insert(__key, __value);
                }
                __map
            }}
        }
        Ty::Tuple(items) => {
            let parts = items.iter().map(|item| decode(item, ctx));
            quote! { (#(#parts,)*) }
        }
        Ty::Union(items) => {
            let (arms, had_null) = unions::strip_null(items);
            match (arms.as_slice(), had_null) {
                ([], _) => quote! { () },
                // `T?` with `T` a type parameter: `Option<T>`'s impl (one
                // presence byte however nullable `T` is).
                ([only], true) if matches!(resolve(only, analysis), Ty::TypeVar(_)) => {
                    quote! { crate::baml_bridge::codec::Decode::decode(__r)? }
                }
                // `json?`: BAML null is `None`, as today.
                ([only], true) if is_json(only, analysis) => quote! {{
                    let __json = crate::baml_bridge::decode_json(__r)?;
                    if __json.is_null() { ::std::option::Option::None } else { ::std::option::Option::Some(__json) }
                }},
                // `T?` where `T` is itself a nullable union: one presence
                // byte for the whole value, and its null is the outer `None`.
                ([only], true) if nullable_member(only, analysis) => {
                    let inner = decode_present(only, ctx);
                    quote! { if __r.bool()? { ::std::option::Option::Some(#inner) } else { ::std::option::Option::None } }
                }
                ([only], true) => {
                    let inner = decode(only, ctx);
                    quote! { if __r.bool()? { ::std::option::Option::Some(#inner) } else { ::std::option::Option::None } }
                }
                ([only], false) => decode(only, ctx),
                (_, false) => quote! { crate::baml_bridge::codec::Decode::decode(__r)? },
                (_, true) => quote! {
                    if __r.bool()? {
                        ::std::option::Option::Some(crate::baml_bridge::codec::Union::decode_present(__r)?)
                    } else {
                        ::std::option::Option::None
                    }
                },
            }
        }
        Ty::Future(..) | Ty::Interface(..) => {
            quote! { crate::baml_bridge::DecodeRef::decode_ref(__r)? }
        }
        other => panic!("native back end: no decoder for `{other}` (checked before emitting)"),
    };
    // A class, enum or union reached through an alias that is boxed at
    // its use site still decodes: `Box<T>` implements `Decode`.
    expr
}

/// The value of `ty` (an expression of its Rust type) that is member `j` of
/// its own flat member list, read after the index (and after the presence
/// byte, which a nullable union has once, for the whole value).
fn member_value(ty: &Ty, j: u32, ctx: &TyCtx<'_>) -> TokenStream {
    let Ty::Union(items) = resolve(ty, ctx.analysis) else {
        return decode(ty, ctx);
    };
    let (arms, had_null) = unions::strip_null(items);
    let value = match arms.as_slice() {
        [only] => member_value(only, j, ctx),
        _ => {
            let rust = translate_ty::translate(ty, ctx)
                .unwrap_or_else(|u| panic!("native back end: union member: {}", u.reason));
            let enum_ty = if had_null {
                quote! { <#rust as crate::baml_bridge::codec::NullableUnion>::Inner }
            } else {
                rust
            };
            quote! { <#enum_ty as crate::baml_bridge::codec::DecodeMember>::decode_member(#j, __r)? }
        }
    };
    if had_null {
        quote! { ::std::option::Option::Some(#value) }
    } else {
        value
    }
}

/// The value of `ty`, a nullable union, once its one presence byte said
/// present: every `Option` layer it has is `Some`.
fn decode_present(ty: &Ty, ctx: &TyCtx<'_>) -> TokenStream {
    let Ty::Union(items) = resolve(ty, ctx.analysis) else {
        return decode(ty, ctx);
    };
    let (arms, had_null) = unions::strip_null(items);
    let core = match arms.as_slice() {
        [] => quote! { () },
        [only] => decode_present(only, ctx),
        _ => quote! { crate::baml_bridge::codec::Union::decode_present(__r)? },
    };
    if had_null {
        quote! { ::std::option::Option::Some(#core) }
    } else {
        core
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

/// The self-describing form, host → library, of `place` (`&T`).
pub(crate) fn encode_dynamic(ty: &Ty, place: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let v = deref(place);
    match resolve(ty, analysis) {
        Ty::Int => quote! { __w.u8(crate::baml_bridge::tag::INT); __w.i64(#v); },
        Ty::Float => quote! { __w.u8(crate::baml_bridge::tag::FLOAT); __w.f64(#v); },
        Ty::Bool => quote! { __w.u8(crate::baml_bridge::tag::BOOL); __w.bool(#v); },
        Ty::String => quote! { __w.u8(crate::baml_bridge::tag::STRING); __w.str(#place); },
        Ty::Uint8Array => quote! { __w.u8(crate::baml_bridge::tag::BYTES); __w.bytes(#place); },
        Ty::Bigint => quote! { __w.u8(crate::baml_bridge::tag::BIGINT); __w.bigint(#place); },
        Ty::Null => quote! { let _ = #place; __w.u8(crate::baml_bridge::tag::NULL); },
        Ty::Literal(lit, ..) => {
            let value = literal(lit);
            match lit {
                baml_base::Literal::String(_) => {
                    quote! { let _ = #place; __w.u8(crate::baml_bridge::tag::STRING); __w.str(&#value); }
                }
                baml_base::Literal::Int(_) => {
                    quote! { let _ = #place; __w.u8(crate::baml_bridge::tag::INT); __w.i64(#value); }
                }
                baml_base::Literal::Bool(_) => {
                    quote! { let _ = #place; __w.u8(crate::baml_bridge::tag::BOOL); __w.bool(#value); }
                }
                baml_base::Literal::Float(_) => {
                    quote! { let _ = #place; __w.u8(crate::baml_bridge::tag::FLOAT); __w.f64(#value); }
                }
                baml_base::Literal::Bigint(_) => {
                    quote! { let _ = #place; __w.u8(crate::baml_bridge::tag::BIGINT); __w.bigint(&#value); }
                }
            }
        }
        Ty::Unknown => quote! { crate::baml_bridge::encode_dynamic(#place, __w); },
        // A recursive alias's self-reference is `unknown` to the library: a
        // plain self-describing value, never the member form.
        Ty::TypeAlias(name) if analysis.is_recursive_alias(name) && is_expanding(name) => {
            plain_encode(name, place, ctx)
        }
        Ty::TypeAlias(name)
            if translate_ty::is_canonical_json(name) || analysis.is_recursive_alias(name) =>
        {
            quote! { crate::baml_bridge::codec::EncodeDynamic::encode_dynamic(#place, __w); }
        }
        Ty::TypeVar(_) | Ty::AssociatedTypeProjection { .. } | Ty::Function { .. } => {
            quote! { crate::baml_bridge::codec::EncodeDynamic::encode_dynamic(#place, __w); }
        }
        Ty::Class(..) | Ty::Enum(_) | Ty::EnumVariant(..) => {
            quote! { crate::baml_bridge::codec::EncodeDynamic::encode_dynamic(#place, __w); }
        }
        Ty::List(inner) => {
            let item = encode_dynamic(inner, &quote! { __item }, ctx);
            let place = recv(place);
            quote! {
                __w.u8(crate::baml_bridge::tag::LIST);
                __w.count(#place.len());
                for __item in #place.iter() { #item }
            }
        }
        Ty::Map { value, .. } => {
            let item = encode_dynamic(value, &quote! { __value }, ctx);
            let place = recv(place);
            quote! {
                __w.u8(crate::baml_bridge::tag::MAP);
                __w.count(#place.len());
                for (__key, __value) in #place.iter() {
                    __w.u8(crate::baml_bridge::tag::STRING);
                    __w.str(__key);
                    #item
                }
            }
        }
        Ty::Tuple(items) => {
            let count = items.len();
            let parts = items.iter().enumerate().map(|(i, item)| {
                let index = syn::Index::from(i);
                let place = recv(place);
                encode_dynamic(item, &quote! { &#place.#index }, ctx)
            });
            quote! { __w.u8(crate::baml_bridge::tag::TUPLE); __w.count(#count); #(#parts)* }
        }
        Ty::Union(items) => {
            let (arms, had_null) = unions::strip_null(items);
            match (arms.as_slice(), had_null) {
                ([], _) => quote! { let _ = #place; __w.u8(crate::baml_bridge::tag::NULL); },
                ([only], true) => {
                    let inner = encode_dynamic(only, &quote! { __some }, ctx);
                    quote! {
                        match #place {
                            ::std::option::Option::Some(__some) => { #inner }
                            ::std::option::Option::None => __w.u8(crate::baml_bridge::tag::NULL),
                        }
                    }
                }
                ([only], false) => encode_dynamic(only, place, ctx),
                (_, false) => {
                    quote! { crate::baml_bridge::codec::EncodeDynamic::encode_dynamic(#place, __w); }
                }
                (_, true) => quote! {
                    match #place {
                        ::std::option::Option::Some(__some) => {
                            crate::baml_bridge::codec::EncodeDynamic::encode_dynamic(__some, __w);
                        }
                        ::std::option::Option::None => __w.u8(crate::baml_bridge::tag::NULL),
                    }
                },
            }
        }
        Ty::Future(..) | Ty::Interface(..) => {
            quote! { crate::baml_bridge::codec::EncodeDynamic::encode_dynamic(#place, __w); }
        }
        other => panic!("native back end: no encoder for `{other}` (checked before emitting)"),
    }
}

/// A thrown value (self-describing, library → host) read as `ty`: an
/// expression of type `Option<T>` that is `None` when the value is not a
/// `ty`. Only classes, enums, strings, ints, floats, bools and unions of
/// them are read; any other declared type stays `None` (the error is then
/// `Error::Runtime`, with the value kept).
fn thrown(ty: &Ty, ctx: &TyCtx<'_>) -> Option<TokenStream> {
    thrown_at(ty, "", ctx)
}

/// [`thrown`] at a position inside the thrown value: `path` walks the
/// declared throws type (`e` a list element, `v` a map value, `tN.` tuple
/// slot N), where a union names its member too.
fn thrown_at(ty: &Ty, path: &str, ctx: &TyCtx<'_>) -> Option<TokenStream> {
    let read = thrown_core(ty, path, ctx)?;
    Some(if multi_member(ty, ctx.analysis) {
        read
    } else {
        kept_member(ty, &read, path, ctx)
    })
}

fn thrown_core(ty: &Ty, path: &str, ctx: &TyCtx<'_>) -> Option<TokenStream> {
    let analysis = ctx.analysis;
    let tables = &analysis.native;
    let read = |tag: TokenStream, value: TokenStream| {
        quote! {
            if __r.u8()? == #tag { ::std::option::Option::Some(#value) } else { ::std::option::Option::None }
        }
    };
    let from_dynamic = |ty: &Ty| -> Option<TokenStream> {
        let rust = translate_ty::translate(ty, ctx).ok()?;
        Some(quote! { <#rust as crate::baml_bridge::codec::FromDynamic>::from_dynamic(__r)? })
    };
    Some(match resolve(ty, analysis) {
        // The runtime's types, a handle class, and a callback's error type
        // (the effect of a function type written without `throws`) read
        // themselves.
        Ty::Class(name, _)
            if is_host_callable(name)
                || analysis.crossing(name) == Some(ClassCrossing::HostValue)
                || native_opaque(name, analysis) =>
        {
            return from_dynamic(ty);
        }
        Ty::TypeVar(_) => return from_dynamic(ty),
        Ty::TypeAlias(name)
            if translate_ty::is_canonical_json(name) || analysis.is_recursive_alias(name) =>
        {
            return from_dynamic(ty);
        }
        Ty::Class(name, _) if analysis.crossing(name) == Some(ClassCrossing::Fields) => {
            let k = tables.type_number(name);
            quote! {
                if __r.u8()? == crate::baml_bridge::tag::INSTANCE && {
                    let __id = __r.u32()?;
                    __r.is_type(__id, #k)?
                } {
                    ::std::option::Option::Some(crate::baml_bridge::codec::Decode::decode(__r)?)
                } else {
                    ::std::option::Option::None
                }
            }
        }
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            let k = tables.type_number(name);
            quote! {
                if __r.u8()? == crate::baml_bridge::tag::ENUM && {
                    let __id = __r.u32()?;
                    __r.is_type(__id, #k)?
                } {
                    ::std::option::Option::Some(crate::baml_bridge::codec::Decode::decode(__r)?)
                } else {
                    ::std::option::Option::None
                }
            }
        }
        Ty::String => read(
            quote! { crate::baml_bridge::tag::STRING },
            quote! { __r.string()? },
        ),
        Ty::Int => read(
            quote! { crate::baml_bridge::tag::INT },
            quote! { __r.i64()? },
        ),
        Ty::Float => read(
            quote! { crate::baml_bridge::tag::FLOAT },
            quote! { __r.f64()? },
        ),
        Ty::Bool => read(
            quote! { crate::baml_bridge::tag::BOOL },
            quote! { __r.bool()? },
        ),
        Ty::Uint8Array => read(
            quote! { crate::baml_bridge::tag::BYTES },
            quote! { __r.bytes()? },
        ),
        Ty::Bigint => read(
            quote! { crate::baml_bridge::tag::BIGINT },
            quote! { __r.bigint()? },
        ),
        Ty::Null => read(quote! { crate::baml_bridge::tag::NULL }, quote! { () }),
        // A literal: its tag, then the value must be the literal's.
        Ty::Literal(lit, ..) => {
            let (tag, matches) = match lit {
                baml_base::Literal::String(s) => {
                    let s = s.as_str();
                    (quote! { STRING }, quote! { __r.string()? == #s })
                }
                baml_base::Literal::Int(i) => (quote! { INT }, quote! { __r.i64()? == #i }),
                baml_base::Literal::Bool(b) => (quote! { BOOL }, quote! { __r.bool()? == #b }),
                baml_base::Literal::Bigint(_) => {
                    let value = literal(lit);
                    (quote! { BIGINT }, quote! { __r.bigint()? == #value })
                }
                baml_base::Literal::Float(_) => return None,
            };
            let value = literal(lit);
            quote! {
                if __r.u8()? == crate::baml_bridge::tag::#tag && #matches {
                    ::std::option::Option::Some(#value)
                } else {
                    ::std::option::Option::None
                }
            }
        }
        Ty::Unknown => {
            quote! { ::std::option::Option::Some(crate::baml_bridge::decode_dynamic(__r)?) }
        }
        Ty::List(inner) => {
            let item = thrown_at(inner, &format!("{path}e"), ctx)?;
            quote! {
                if __r.u8()? == crate::baml_bridge::tag::LIST {
                    let __n = __r.count()?;
                    let mut __items = ::std::vec::Vec::with_capacity(__r.capacity(__n));
                    let mut __all = true;
                    for _ in 0..__n {
                        let __item = #item;
                        match __item {
                            ::std::option::Option::Some(__v) => __items.push(__v),
                            ::std::option::Option::None => { __all = false; break; }
                        }
                    }
                    if __all { ::std::option::Option::Some(__items) } else { ::std::option::Option::None }
                } else {
                    ::std::option::Option::None
                }
            }
        }
        Ty::Tuple(items) => {
            let count = items.len();
            let reads = items
                .iter()
                .enumerate()
                .map(|(i, item)| thrown_at(item, &format!("{path}t{i}."), ctx))
                .collect::<Option<Vec<_>>>()?;
            let parts: Vec<_> = (0..count).map(|i| quote::format_ident!("__t{i}")).collect();
            let values: Vec<_> = (0..count).map(|i| quote::format_ident!("__v{i}")).collect();
            quote! {
                if __r.u8()? == crate::baml_bridge::tag::TUPLE && __r.count()? == #count {
                    let mut __all = true;
                    #(
                        let #parts = if __all {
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
                        ::std::option::Option::None
                    }
                }  else {
                    ::std::option::Option::None
                }
            }
        }
        Ty::Map { value, .. } => {
            let item = thrown_at(value, &format!("{path}v"), ctx)?;
            quote! {
                if __r.u8()? == crate::baml_bridge::tag::MAP {
                    let __n = __r.count()?;
                    let mut __map = crate::baml_bridge::Map::with_capacity(__r.capacity(__n));
                    let mut __all = true;
                    for _ in 0..__n {
                        if __r.u8()? != crate::baml_bridge::tag::STRING { __all = false; break; }
                        let __key = __r.string()?;
                        let __item = #item;
                        match __item {
                            ::std::option::Option::Some(__v) => { __map.insert(__key, __v); }
                            ::std::option::Option::None => { __all = false; break; }
                        }
                    }
                    if __all { ::std::option::Option::Some(__map) } else { ::std::option::Option::None }
                } else {
                    ::std::option::Option::None
                }
            }
        }
        // `null` among the flat members (written, or behind an alias).
        Ty::Union(items)
            if (unions::strip_null(items).1
                || ctx.unions.flat(items).is_some_and(|flat| flat.nullable))
                && !unions::strip_null(items).0.is_empty() =>
        {
            let (arms, _) = unions::strip_null(items);
            let inner = thrown_union(&arms, path, ctx)?;
            quote! {
                {
                    let __start = __r.position();
                    if __r.u8()? == crate::baml_bridge::tag::NULL {
                        ::std::option::Option::Some(::std::option::Option::None)
                    } else {
                        __r.seek(__start);
                        let __inner = #inner;
                        __inner.map(::std::option::Option::Some)
                    }
                }
            }
        }
        Ty::Union(items) => return thrown_union(&unions::strip_null(items).0, path, ctx),
        _ => return None,
    })
}

/// [`thrown_at`] for a union's members other than `null` (as written).
fn thrown_union(arms: &[Ty], path: &str, ctx: &TyCtx<'_>) -> Option<TokenStream> {
    // Written arms that flatten to one member (`A9 | bool` with
    // `A9 = bool?`) are that member.
    if let Some(flat) = ctx.unions.flat(arms)
        && let [only] = flat.members.as_slice()
    {
        return thrown_at(only, path, ctx);
    }
    Some(match arms {
        [only] => return thrown_at(only, path, ctx),
        arms => {
            let union_enum = ctx.unions.lookup(ctx.leaf, arms)?;
            // The enum in expression position (`Enum::<E>` when it
            // is generic over a callback's error type, which a local
            // `type` item could not name).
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
            // In the order the union is written (rule 9).
            let tries = union_enum
                .trial_order
                .iter()
                .map(|&index| &union_enum.arms[index])
                .filter_map(|arm| {
                    let variant = idents::ident(&arm.variant);
                    Some(match &arm.kind {
                        UnionArmKind::Payload(arm_ty) => {
                            let read = thrown_at(arm_ty, path, ctx)?;
                            quote! {
                                __r.seek(__start);
                                let __read = #read;
                                if let ::std::option::Option::Some(__v) = __read {
                                    break ::std::option::Option::Some(#expr_path::#variant(__v));
                                }
                            }
                        }
                        UnionArmKind::Literal(literal) => {
                            let LiteralCodec { tag, read_is, .. } = literal_codec(literal);
                            quote! {
                                __r.seek(__start);
                                if __r.u8()? == #tag && #read_is {
                                    break ::std::option::Option::Some(#expr_path::#variant);
                                }
                            }
                        }
                    })
                });
            let at = path;
            let path = union_path(union_enum, ctx);
            let member = thrown_member(union_enum, arms, &expr_path, at, ctx);
            quote! {
                {
                    let __start = __r.position();
                    #[allow(clippy::never_loop)]
                    loop {
                        #member
                        #(#tries)*
                        break ::std::option::Option::None::<#path>;
                    }
                }
            }
        }
    })
}

/// Whether a type is a union of two or more flat members.
fn multi_member(ty: &Ty, analysis: &Analysis) -> bool {
    match resolve(ty, analysis) {
        Ty::Union(items) => flat_arms(&unions::strip_null(items).0, analysis).len() >= 2,
        _ => false,
    }
}

/// The thrown decoder of a type that is not a union of several members, at
/// a position whose declared type may be one (the Rust error type keeps one
/// member of a throws union, `throws null[] | int` is `Error<i64>`, also
/// inside lists, maps and tuples): the member form is read when the library
/// names that member, else `read` (the value's own tags).
fn kept_member(kept: &Ty, read: &TokenStream, path: &str, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let (inner, nullable) = match resolve(kept, analysis) {
        Ty::Union(items) => match unions::strip_null(items) {
            (arms, had_null) if arms.len() == 1 => (arms[0].clone(), had_null),
            _ => (kept.clone(), false),
        },
        _ => (kept.clone(), false),
    };
    // `unknown` and a type variable read themselves (never a member form).
    if matches!(resolve(&inner, analysis), Ty::Unknown | Ty::TypeVar(_))
        || is_json(&inner, analysis)
    {
        return read.clone();
    }
    let wrap = |value: TokenStream| {
        if nullable {
            quote! { ::std::option::Option::Some(#value) }
        } else {
            value
        }
    };
    // A scalar keeps literal members too (`"a" | string` kept as `String`):
    // the runtime reads the member's value, a literal's without bytes.
    let scalar = |variant: TokenStream, extra: TokenStream| {
        let some = wrap(quote! { __v });
        quote! {
            match __r.member_value(__index, #path)? {
                ::std::option::Option::Some(crate::baml_bridge::Value::#variant(__v)) #extra => {
                    ::std::option::Option::Some(#some)
                }
                _ => ::std::option::Option::None,
            }
        }
    };
    let member = match resolve(&inner, analysis) {
        Ty::String => scalar(quote! { String }, TokenStream::new()),
        Ty::Int => scalar(quote! { Int }, TokenStream::new()),
        Ty::Float => scalar(quote! { Float }, TokenStream::new()),
        Ty::Bool => scalar(quote! { Bool }, TokenStream::new()),
        Ty::Bigint => scalar(quote! { BigInt }, TokenStream::new()),
        Ty::Uint8Array => scalar(quote! { Bytes }, TokenStream::new()),
        _ => {
            let key = member_key(&inner, analysis);
            let value = wrap(decode(&inner, ctx));
            quote! {
                match __r.member_arm(__index, #path, &[&[#key]])? {
                    ::std::option::Option::Some((0, _)) => ::std::option::Option::Some(#value),
                    _ => ::std::option::Option::None,
                }
            }
        }
    };
    quote! {{
        let __start = __r.position();
        if __r.u8()? == crate::baml_bridge::tag::MEMBER {
            let __index = __r.u32()?;
            #member
        } else {
            __r.seek(__start);
            #read
        }
    }}
}

/// A thrown value whose declared type is this union names its member (tag
/// 16, the index in the flat member list, the member's typed form): the
/// statements reading that form at the top of the thrown decoder's loop.
/// The library lists a throws union in its own order, so the runtime maps
/// the index to an arm (and the arm's own member) by type.
fn thrown_member(
    union_enum: &UnionEnum,
    _arms: &[Ty],
    path: &TokenStream,
    at: &str,
    ctx: &TyCtx<'_>,
) -> TokenStream {
    let analysis = ctx.analysis;
    let mut tables = Vec::new();
    let mut cases = Vec::new();
    for (k, arm) in union_enum.arms.iter().enumerate() {
        let variant = idents::ident(&arm.variant);
        match &arm.kind {
            UnionArmKind::Payload(ty) => {
                let members: Vec<&Ty> = flat_arms(std::slice::from_ref(ty), analysis);
                let keys: Vec<String> = members.iter().map(|m| member_key(m, analysis)).collect();
                tables.push(quote! { &[#(#keys),*] });
                for (j, member) in members.iter().enumerate() {
                    let ju = u32::try_from(j).expect("union arity fits u32");
                    let value = match resolve(member, analysis) {
                        // `unknown`'s typed form is self-describing: a type
                        // variable (a callback's error) reads itself.
                        Ty::TypeVar(_) if matches!(resolve(ty, analysis), Ty::TypeVar(_)) => {
                            let Ok(rust) = translate_ty::translate(ty, ctx) else {
                                return TokenStream::new();
                            };
                            cases.push(quote! {
                                ::std::option::Option::Some((#k, #ju)) =>
                                    <#rust as crate::baml_bridge::codec::FromDynamic>::from_dynamic(__r)?
                                        .map(#path::#variant),
                            });
                            continue;
                        }
                        Ty::TypeVar(_) => return TokenStream::new(),
                        _ => member_value(ty, ju, ctx),
                    };
                    cases.push(quote! {
                        ::std::option::Option::Some((#k, #ju)) =>
                            ::std::option::Option::Some(#path::#variant(#value)),
                    });
                }
            }
            UnionArmKind::Literal(literal) => {
                let key = format!("lit:{}", literal_shape(literal));
                tables.push(quote! { &[#key] });
                cases.push(quote! {
                    ::std::option::Option::Some((#k, 0u32)) => ::std::option::Option::Some(#path::#variant),
                });
            }
        }
    }
    quote! {
        if __r.u8()? == crate::baml_bridge::tag::MEMBER {
            let __index = __r.u32()?;
            #[allow(unreachable_patterns)]
            break match __r.member_arm(__index, #at, &[#(#tables),*])? {
                #(#cases)*
                _ => ::std::option::Option::None,
            };
        }
    }
}

fn union_path(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> TokenStream {
    let ident = idents::ident(&union_enum.rust_name);
    let mods = ctx.leaf.iter().map(|seg| idents::ident(seg));
    // A union with a type-variable arm (a callback's error, `int | E`) is
    // generic over it; the binding has the same parameter in scope.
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

/// The codec impls of a class crossing by its fields.
pub(crate) fn class_impls(
    name: &Name,
    properties: &[ClassProperty],
    field_ctx: &TyCtx<'_>,
) -> TokenStream {
    let analysis = field_ctx.analysis;
    let ident = idents::ident(analysis.names.type_name(name));
    let k = analysis.native.type_number(name);
    let qualified = library_name(name);
    // A generic class: `impl<T: BamlValue> … for Box<T>`, its fields of
    // type `T` read and written through `T`'s own impls.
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
        // A field on a containment cycle is boxed as a whole (an alias of
        // an optional class, for one): encode through the box, and box the
        // decoded value.
        let boxed = translate_ty::translate(&prop.ty, field_ctx)
            .map(|ty| ty.to_string().starts_with(":: std :: boxed :: Box <"))
            .unwrap_or(false);
        if boxed {
            encodes.push(encode(&prop.ty, &quote! { &*self.#field }, field_ctx));
            let value = decode(&prop.ty, field_ctx);
            decodes.push(quote! { #field: ::std::boxed::Box::new(#value) });
        } else {
            encodes.push(encode(&prop.ty, &quote! { &self.#field }, field_ctx));
            let value = decode(&prop.ty, field_ctx);
            decodes.push(quote! { #field: #value });
        }
    }
    quote! {
        impl #impl_generics crate::baml_bridge::codec::BamlType for #ident #ty_generics {
            fn baml_type() -> crate::baml_bridge::serde_json::Value {
                crate::baml_bridge::named_type("class", #qualified, ::std::vec![#(#type_args),*])
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Encode for #ident #ty_generics {
            fn encode(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                // One level per class: a value deeper than the library reads
                // is refused here, as `EncodeError::TooDeep`.
                if !__w.enter() {
                    return;
                }
                #(#encodes)*
                __w.leave();
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Decode for #ident #ty_generics {
            #[allow(unused_variables)]
            fn decode(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                ::std::result::Result::Ok(Self { #(#decodes,)* })
            }
        }

        impl #impl_generics crate::baml_bridge::codec::EncodeDynamic for #ident #ty_generics {
            fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.u8(crate::baml_bridge::tag::INSTANCE);
                let __id = __w.type_id(#k);
                __w.u32(__id);
                crate::baml_bridge::codec::Encode::encode(self, __w);
            }
        }

        impl #impl_generics crate::baml_bridge::codec::FromDynamic for #ident #ty_generics {
            fn from_dynamic(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                if __r.u8()? != crate::baml_bridge::tag::INSTANCE {
                    return ::std::result::Result::Ok(::std::option::Option::None);
                }
                let __id = __r.u32()?;
                if !__r.is_type(__id, #k)? {
                    return ::std::result::Result::Ok(::std::option::Option::None);
                }
                crate::baml_bridge::codec::Decode::decode(__r).map(::std::option::Option::Some)
            }
        }
    }
}

/// A class that crosses as a handle (an opaque class, or one with a
/// private field): a struct that owns the handle, released when its last
/// clone is dropped; it has no fields and no constructor, and two values
/// are equal when they hold the same handle. Its methods send the handle.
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
                __w.handle(&self.0);
            }
        }

        impl crate::baml_bridge::codec::Decode for #ident {
            fn decode(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                __r.handle().map(Self)
            }
        }

        impl crate::baml_bridge::codec::EncodeDynamic for #ident {
            fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.u8(crate::baml_bridge::tag::INSTANCE);
                let __id = __w.type_id(#k);
                __w.u32(__id);
                __w.handle(&self.0);
            }
        }

        impl crate::baml_bridge::codec::FromDynamic for #ident {
            fn from_dynamic(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                if __r.u8()? != crate::baml_bridge::tag::INSTANCE {
                    return ::std::result::Result::Ok(::std::option::Option::None);
                }
                let __id = __r.u32()?;
                if !__r.is_type(__id, #k)? {
                    return ::std::result::Result::Ok(::std::option::Option::None);
                }
                __r.handle().map(|handle| ::std::option::Option::Some(Self(handle)))
            }
        }
    };
    let ref_impls = crate::bridge3::emit_opaque_ref_impls(name, analysis);
    quote! { #out #ref_impls }
}

/// The codec impls of an enum: the variant's index in declaration order.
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
        quote! { __w.u32(match self { #(#encode_arms,)* }); }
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
                __w.u8(crate::baml_bridge::tag::ENUM);
                let __id = __w.type_id(#k);
                __w.u32(__id);
                crate::baml_bridge::codec::Encode::encode(self, __w);
            }
        }

        impl crate::baml_bridge::codec::FromDynamic for #ident {
            fn from_dynamic(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                if __r.u8()? != crate::baml_bridge::tag::ENUM {
                    return ::std::result::Result::Ok(::std::option::Option::None);
                }
                let __id = __r.u32()?;
                if !__r.is_type(__id, #k)? {
                    return ::std::result::Result::Ok(::std::option::Option::None);
                }
                crate::baml_bridge::codec::Decode::decode(__r).map(::std::option::Option::Some)
            }
        }
    };
    let ref_impls = crate::bridge3::emit_enum_ref_impls(name, enum_, analysis);
    quote! { #base #ref_impls }
}

/// The codecs of a generic union whose arms are all plain payloads, laid out
/// per instantiation by `baml_bridge::UnionLayout` (the members as the
/// library lays out the instance; matching a value: its own arm; reading
/// one: the first arm in written order that has its member).
fn generic_union_impls(
    union_enum: &UnionEnum,
    ident: &proc_macro2::Ident,
    impl_generics: &TokenStream,
    ty_generics: &TokenStream,
    member_types: &[TokenStream],
    written_member_types: &[&TokenStream],
    ctx: &TyCtx<'_>,
) -> TokenStream {
    let analysis = ctx.analysis;
    let name = union_enum.rust_name.as_str();
    let written: Vec<usize> = union_enum.trial_order.clone();
    let layout = quote! {
        crate::baml_bridge::UnionLayout::of(#name, &[#(#member_types),*], &[#(#written),*])
    };
    let mut arm_of = Vec::new();
    let mut typed = Vec::new();
    let mut dynamic = Vec::new();
    let mut decode_arms = Vec::new();
    let mut from_dyn = Vec::new();
    let mut nullable_params: Vec<proc_macro2::Ident> = Vec::new();
    for (k, arm) in union_enum.arms.iter().enumerate() {
        let UnionArmKind::Payload(ty) = &arm.kind else {
            unreachable!("only payload arms take this path")
        };
        let variant = idents::ident(&arm.variant);
        arm_of.push(quote! { Self::#variant(_) => #k, });
        let enc = encode(ty, &quote! { __value }, ctx);
        typed.push(quote! { Self::#variant(__value) => { #enc } });
        let dyn_enc = encode_dynamic(ty, &quote! { __value }, ctx);
        dynamic.push(quote! { Self::#variant(__value) => { #dyn_enc } });
        let dec = decode(ty, ctx);
        decode_arms.push(quote! { #k => Self::#variant(#dec), });
        from_dyn.push(quote! {
            __r.seek(__start);
            if let ::std::option::Option::Some(__value) = crate::baml_bridge::codec::FromDynamic::from_dynamic(__r)? {
                return ::std::result::Result::Ok(::std::option::Option::Some(Self::#variant(__value)));
            }
        });
        if let Ty::TypeVar(v) = resolve(ty, analysis) {
            let param = idents::ident(v.as_str());
            if !nullable_params.contains(&param) {
                nullable_params.push(param);
            }
        }
    }
    let from_dyn: Vec<&TokenStream> = written.iter().filter_map(|&k| from_dyn.get(k)).collect();
    let arity = union_enum.arms.len();
    let refused = quote! {
        match #layout {
            ::std::result::Result::Ok(__layout) => __layout,
            ::std::result::Result::Err(__why) => {
                __w.refuse(__why);
                return;
            }
        }
    };
    let layout_or_err = quote! {
        #layout.map_err(|reason| crate::baml_bridge::DecodeError::TypeMismatch { reason })?
    };
    quote! {
        impl #impl_generics #ident #ty_generics {
            /// The value after its presence byte (if the union has one) and
            /// before its member number, as laid out for these type
            /// arguments.
            #[doc(hidden)]
            fn __decode_present(
                __layout: &crate::baml_bridge::UnionLayout,
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let __number = if __layout.single() { 0 } else { __r.u32()? };
                Self::__decode_number(__layout, __number, __r)
            }

            /// The value of member `__number`: the first arm, in written
            /// order, that has that member.
            #[doc(hidden)]
            fn __decode_number(
                __layout: &crate::baml_bridge::UnionLayout,
                __number: ::core::primitive::u32,
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let __arm = __layout.arm(#name, __number)?;
                if __layout.optional(__arm) {
                    __r.present_next();
                }
                ::std::result::Result::Ok(match __arm {
                    #(#decode_arms)*
                    _ => return ::std::result::Result::Err(crate::baml_bridge::DecodeError::InvalidUnionOptionIndex {
                        union: #name,
                        index: __number,
                        arm_count: #arity,
                    }),
                })
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Encode for #ident #ty_generics {
            const NULLABLE: bool = false #(|| <#nullable_params as crate::baml_bridge::codec::Encode>::NULLABLE)*;
            fn encode(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                let __layout = #refused;
                let __arm = match self { #(#arm_of)* };
                __layout.before_value(__w, __arm);
                let __start = __w.position();
                match self { #(#typed)* }
                __layout.after_value(__w, __arm, __start);
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Decode for #ident #ty_generics {
            const NULLABLE: bool = false #(|| <#nullable_params as crate::baml_bridge::codec::Decode>::NULLABLE)*;
            fn decode(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let __layout = #layout_or_err;
                let __start = __r.position();
                if __layout.nullable() && !__r.bool()? {
                    // Null: the first optional arm's own null.
                    __r.seek(__start);
                    let __arm = __layout.null_arm();
                    return ::std::result::Result::Ok(match __arm {
                        #(#decode_arms)*
                        _ => return ::std::result::Result::Err(crate::baml_bridge::DecodeError::InvalidUnionOptionIndex {
                            union: #name,
                            index: 0,
                            arm_count: #arity,
                        }),
                    });
                }
                Self::__decode_present(&__layout, __r)
            }
        }

        impl #impl_generics crate::baml_bridge::codec::EncodeMember for #ident #ty_generics {
            fn member(&self) -> ::core::primitive::u32 {
                let __arm = match self { #(#arm_of)* };
                #layout.map_or(0, |__layout| __layout.number(__arm))
            }
            fn encode_member_value(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                let __layout = #refused;
                let __arm = match self { #(#arm_of)* };
                let __start = __w.position();
                match self { #(#typed)* }
                __layout.member_value_end(__w, __arm, __start);
            }
        }

        impl #impl_generics crate::baml_bridge::codec::DecodeMember for #ident #ty_generics {
            fn decode_member(__index: ::core::primitive::u32, __r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let __layout = #layout_or_err;
                Self::__decode_number(&__layout, __index, __r)
            }
        }

        impl #impl_generics crate::baml_bridge::codec::EncodeDynamic for #ident #ty_generics {
            /// Self-describing: the member is named too (tag 16), unless one
            /// member is left (the value's own tag).
            fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                let __layout = #refused;
                if __layout.single() {
                    match self { #(#dynamic)* }
                    return;
                }
                let __arm = match self { #(#arm_of)* };
                if __layout.optional(__arm) {
                    let __start = __w.position();
                    match self { #(#typed)* }
                    __layout.dynamic_end(__w, __arm, __start);
                } else {
                    __w.u8(crate::baml_bridge::tag::MEMBER);
                    __w.u32(__layout.number(__arm));
                    match self { #(#typed)* }
                }
            }
        }

        impl #impl_generics crate::baml_bridge::codec::FromDynamic for #ident #ty_generics {
            fn from_dynamic(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __start = __r.position();
                if __r.u8()? == crate::baml_bridge::tag::MEMBER {
                    let __index = __r.u32()?;
                    return <Self as crate::baml_bridge::codec::DecodeMember>::decode_member(__index, __r)
                        .map(::std::option::Option::Some);
                }
                #(#from_dyn)*
                ::std::result::Result::Ok(::std::option::Option::None)
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Union for #ident #ty_generics {
            fn encode_present(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                // A nullable layout writes its own presence byte.
                if !#layout.is_ok_and(|__layout| __layout.nullable()) {
                    __w.bool(true);
                }
                crate::baml_bridge::codec::Encode::encode(self, __w);
            }
            fn decode_present(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let __layout = #layout_or_err;
                Self::__decode_present(&__layout, __r)
            }
        }

        impl #impl_generics crate::baml_bridge::codec::BamlType for #ident #ty_generics {
            fn baml_type() -> crate::baml_bridge::serde_json::Value {
                crate::baml_bridge::union_type(::std::vec![#(#written_member_types),*])
            }
        }
    }
}

/// The member form of one union arm's value (`place`, of the arm's Rust
/// type): an expression for its index in the union's flat member list, and
/// the statements that write the member's typed value. `table` maps the
/// arm's own flat members to the union's; an arm that is a union itself
/// (through an alias) asks its enum for its own index, through any number
/// of `Option` layers (whose `None` the union's presence byte wrote).
fn arm_member(
    ty: &Ty,
    place: &TokenStream,
    table: &[u32],
    depth: usize,
    ctx: &TyCtx<'_>,
) -> (TokenStream, TokenStream) {
    let analysis = ctx.analysis;
    let Ty::Union(items) = resolve(ty, analysis) else {
        let i = table.first().copied().unwrap_or(0);
        return (quote! { #i }, encode(ty, place, ctx));
    };
    let (arms, had_null) = unions::strip_null(items);
    let inner = quote::format_ident!("__m{depth}");
    let (index, value) = match arms.as_slice() {
        [] => (quote! { 0 }, TokenStream::new()),
        [only] => arm_member(only, &quote! { #inner }, table, depth + 1, ctx),
        _ => (
            quote! { [#(#table),*][crate::baml_bridge::codec::EncodeMember::member(#inner) as usize] },
            quote! { crate::baml_bridge::codec::EncodeMember::encode_member_value(#inner, __w); },
        ),
    };
    if had_null {
        (
            quote! {
                match #place {
                    ::std::option::Option::Some(#inner) => #index,
                    ::std::option::Option::None => 0,
                }
            },
            quote! {
                match #place {
                    ::std::option::Option::Some(#inner) => { #value }
                    ::std::option::Option::None => __w.invalid("a present value"),
                }
            },
        )
    } else {
        (
            quote! {{ let #inner = #place; #index }},
            quote! {{ let #inner = #place; #value }},
        )
    }
}

/// The codec impls of a synthesized union enum. From host to library a
/// union names its member (tag 16, its index in the flat member list, then
/// the member's typed form), or is self-describing where the library does
/// not take that form yet; from library to host it is the member's index,
/// in the order the library lists, then the member's typed form. The
/// load-time shape check guarantees that order is the arm order here.
pub(crate) fn union_impls(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> TokenStream {
    match &union_enum.recursive_alias {
        Some(alias) => expanding(alias, || {
            let impls = union_impls_of(union_enum, ctx);
            if impls.is_empty() {
                return impls;
            }
            let plain = plain_encoder(union_enum, ctx);
            quote! { #impls #plain }
        }),
        None => union_impls_of(union_enum, ctx),
    }
}

/// The plain self-describing form of a recursive alias's enum, where the
/// library describes the alias as `unknown` (its self-references): each
/// member's own self-describing value, without the member form.
fn plain_encoder(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> TokenStream {
    let ident = idents::ident(&union_enum.rust_name);
    let arms = union_enum.arms.iter().map(|arm| {
        let variant = idents::ident(&arm.variant);
        match &arm.kind {
            UnionArmKind::Payload(ty) => {
                let write = encode_dynamic(ty, &quote! { __value }, ctx);
                quote! { Self::#variant(__value) => { #write } }
            }
            UnionArmKind::Literal(literal) => {
                let LiteralCodec { tag, write, .. } = literal_codec(literal);
                quote! { Self::#variant => { __w.u8(#tag); #write } }
            }
        }
    });
    quote! {
        impl #ident {
            /// The value self-describing without naming its member, as the
            /// library reads a recursive alias's reference to itself.
            #[doc(hidden)]
            pub fn __encode_plain(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                if !__w.enter() {
                    return;
                }
                match self {
                    #(#arms)*
                }
                __w.leave();
            }
        }
    }
}

fn union_impls_of(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    // A union that cannot cross only appears in signatures the native back
    // end skipped: it gets no codecs, so nothing that cannot compile.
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
    // Generic over a callback's error type: its thrown values are read
    // inline, and it gets no codecs.
    if union_enum
        .generic_params
        .iter()
        .any(|p| !analysis.native.type_param_names.contains(p))
    {
        return TokenStream::new();
    }
    let ident = idents::ident(&union_enum.rust_name);
    let name = union_enum.rust_name.as_str();
    // A generic union (`TOrString<T>`): `impl<T: BamlValue> … for
    // TOrString<T>`. Its member indexes are fixed here, which holds while
    // every arm stays one member for the library: an instantiation that
    // makes an arm a union or an optional, or two arms the same type, is
    // refused at run time rather than read with the wrong index.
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
    // The union as the library is told it (a generic function's type
    // argument): its members in the order the union is written, which is
    // the order a value that fits several is matched by (rule 9).
    let written_member_types: Vec<&TokenStream> = union_enum
        .trial_order
        .iter()
        .filter_map(|&index| member_types.get(index))
        .collect();
    // A generic union whose arms are all plain payloads is laid out at run
    // time, per instantiation (`baml_bridge::UnionLayout`): arms that become
    // the same type are one member, an optional arm makes it nullable.
    if !params.is_empty()
        && union_enum.arms.iter().all(|arm| match &arm.kind {
            UnionArmKind::Payload(ty) => !nullable_member(ty, analysis),
            UnionArmKind::Literal(_) => false,
        })
    {
        return generic_union_impls(
            union_enum,
            &ident,
            &impl_generics,
            &ty_generics,
            &member_types,
            &written_member_types,
            ctx,
        );
    }
    let (refuse_encode, refuse_decode) = if params.is_empty() {
        (TokenStream::new(), TokenStream::new())
    } else {
        (
            quote! {
                if let ::std::option::Option::Some(__why) =
                    crate::baml_bridge::generic_union_refusal(#name, &[#(#member_types),*])
                {
                    __w.refuse(__why);
                    return;
                }
            },
            quote! {
                if let ::std::option::Option::Some(__why) =
                    crate::baml_bridge::generic_union_refusal(#name, &[#(#member_types),*])
                {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::TypeMismatch { reason: __why });
                }
            },
        )
    };
    // A member that is a nullable union (`OIS` in `OIS | bool`) makes the
    // union carry its own presence byte; its null is that member's `None`.
    let wire_optional = union_enum.arms.iter().any(|arm| match &arm.kind {
        UnionArmKind::Payload(ty) => nullable_member(ty, analysis),
        UnionArmKind::Literal(_) => false,
    });
    let mut dyn_arms = Vec::new();
    let mut typed_arms = Vec::new();
    // When every member is one type for the library (`A9 | bool` with
    // `type A9 = bool | null`), `describe` lists that type and the typed
    // form is that type's, not self-describing.
    let mut single_arms = Vec::new();
    // The patterns of a null value (a nullable member's own null).
    let mut null_arms = Vec::new();
    let presence = if wire_optional {
        quote! { __w.bool(true); }
    } else {
        quote! {}
    };
    let mut decode_arms = Vec::new();
    let mut null_value = None;
    // Member indexes are over the union's flat member list (`flat_arms`):
    // an arm that is a union behind an alias stands for several members,
    // and a member repeated by a later arm belongs to the first arm that
    // has it (the library dropped the repeat), so that later arm never
    // decodes it.
    let own_members: Vec<Vec<String>> = union_enum
        .arms
        .iter()
        .map(|arm| match &arm.kind {
            UnionArmKind::Payload(ty) => flat_arms(std::slice::from_ref(ty), analysis)
                .into_iter()
                .map(|member| member_key(member, analysis))
                .collect(),
            UnionArmKind::Literal(literal) => vec![format!("lit:{}", literal_shape(literal))],
        })
        .collect();
    let mut flat: Vec<&str> = Vec::new();
    // Per arm: (index in the union's list, index in the arm's own list).
    let mut owned: Vec<Vec<(u32, u32)>> = vec![Vec::new(); union_enum.arms.len()];
    // Members are numbered in the canonical order (rule 9), the order the
    // library numbers them in wherever the union is written.
    let mut by_number: Vec<usize> = (0..union_enum.arms.len()).collect();
    canonical_sort(&mut by_number, |&k| &union_enum.arms[k].canonical, analysis);
    // A generic union's members move with the instantiation: the numbers
    // fixed here (a type parameter as `erased`) are mapped to the numbers
    // of the instance's own canonical order at run time.
    let (remap_member, remap_decode) = if params.is_empty() {
        (quote! { __number }, TokenStream::new())
    } else {
        let static_types: Vec<&TokenStream> = by_number.iter().map(|&k| &member_types[k]).collect();
        (
            quote! { crate::baml_bridge::union_member_number(&[#(#static_types),*], __number) },
            quote! { let __index = crate::baml_bridge::union_member_index(&[#(#static_types),*], __index); },
        )
    };
    for &k in &by_number {
        let members = &own_members[k];
        for (j, key) in members.iter().enumerate() {
            if !flat.contains(&key.as_str()) {
                let i = u32::try_from(flat.len()).expect("union arity fits u32");
                let j = u32::try_from(j).expect("union arity fits u32");
                owned[k].push((i, j));
                flat.push(key);
            }
        }
    }
    // The member form (tag 16, host → library): per arm, its index in the
    // flat list and its typed value.
    let mut member_arms = Vec::new();
    let mut member_value_arms = Vec::new();
    // The self-describing form, library → host: the first arm the value
    // is (a callback's argument, a function value's result).
    let mut from_dyn_arms = Vec::new();
    for (k, arm) in union_enum.arms.iter().enumerate() {
        let variant = idents::ident(&arm.variant);
        let table: Vec<u32> = own_members[k]
            .iter()
            .map(|key| {
                let i = flat.iter().position(|f| f == key).unwrap_or(0);
                u32::try_from(i).expect("union arity fits u32")
            })
            .collect();
        match &arm.kind {
            UnionArmKind::Payload(ty) => {
                let (index, value) = arm_member(ty, &quote! { __value }, &table, 0, ctx);
                member_arms.push(quote! { Self::#variant(__value) => #index, });
                member_value_arms.push(quote! { Self::#variant(__value) => { #value } });
                from_dyn_arms.push(quote! {
                    __r.seek(__start);
                    if let ::std::option::Option::Some(__value) = crate::baml_bridge::codec::FromDynamic::from_dynamic(__r)? {
                        return ::std::result::Result::Ok(::std::option::Option::Some(Self::#variant(__value)));
                    }
                });
            }
            UnionArmKind::Literal(literal) => {
                let i = table.first().copied().unwrap_or(0);
                member_arms.push(quote! { Self::#variant => #i, });
                member_value_arms.push(quote! { Self::#variant => {} });
                let LiteralCodec { tag, read_is, .. } = literal_codec(literal);
                from_dyn_arms.push(quote! {
                    __r.seek(__start);
                    if __r.u8()? == #tag && #read_is {
                        return ::std::result::Result::Ok(::std::option::Option::Some(Self::#variant));
                    }
                });
            }
        }
    }
    // A value that fits several arms is matched to the first of them in the
    // order the union is written (rule 9).
    let from_dyn_arms: Vec<TokenStream> = union_enum
        .trial_order
        .iter()
        .filter_map(|&index| from_dyn_arms.get(index).cloned())
        .collect();
    for (k, arm) in union_enum.arms.iter().enumerate() {
        let variant = idents::ident(&arm.variant);
        match &arm.kind {
            // A member that is a nullable union without `null` of its own
            // (`M` in `M | bool`, `type M = N | C0`, `type N = int?`): its
            // payload is an enum that writes its own presence byte (the
            // outer union's, since the library has one for the whole
            // value), and its null is the outer union's null.
            UnionArmKind::Payload(ty)
                if nullable_member(ty, analysis) && !option_payload(ty, analysis) =>
            {
                let dynamic = encode_dynamic(ty, &quote! { __value }, ctx);
                dyn_arms.push(quote! { Self::#variant(__value) => { #dynamic } });
                typed_arms.push(quote! {
                    Self::#variant(__value) => {
                        if crate::baml_bridge::codec::Nullable::is_null(__value) {
                            __w.bool(false);
                        } else {
                            __w.bool(true);
                            #dynamic
                        }
                    }
                });
                // Every member is one type: the member's own typed form,
                // after the presence byte it writes.
                single_arms.push(quote! {
                    Self::#variant(__value) => { crate::baml_bridge::codec::Encode::encode(__value, __w); }
                });
                null_arms.push(quote! {
                    Self::#variant(__value) => crate::baml_bridge::codec::Nullable::is_null(__value),
                });
                null_value.get_or_insert_with(
                    || quote! { Self::#variant(crate::baml_bridge::codec::Nullable::null_value()) },
                );
                for (i, j) in &owned[k] {
                    let value = member_value(ty, *j, ctx);
                    decode_arms.push(quote! { #i => Self::#variant(#value) });
                }
            }
            UnionArmKind::Payload(ty) if nullable_member(ty, analysis) => {
                let inner_arms: Vec<Ty> = flat_arms(std::slice::from_ref(ty), analysis)
                    .into_iter()
                    .cloned()
                    .collect();
                let inner_ty = match inner_arms.as_slice() {
                    [only] => only.clone(),
                    _ => Ty::Union(inner_arms.clone().into()),
                };
                let dynamic = encode_dynamic(&inner_ty, &quote! { __value }, ctx);
                dyn_arms.push(quote! {
                    Self::#variant(::std::option::Option::None) => __w.u8(crate::baml_bridge::tag::NULL),
                    Self::#variant(::std::option::Option::Some(__value)) => { #dynamic }
                });
                typed_arms.push(quote! {
                    Self::#variant(::std::option::Option::None) => __w.bool(false),
                    Self::#variant(::std::option::Option::Some(__value)) => { __w.bool(true); #dynamic }
                });
                let present = match resolve(ty, analysis) {
                    Ty::Union(items) => Ty::Union(unions::strip_null(items).0.into()),
                    other => other.clone(),
                };
                let typed = encode(&present, &quote! { __value }, ctx);
                single_arms.push(quote! {
                    Self::#variant(::std::option::Option::None) => __w.bool(false),
                    Self::#variant(::std::option::Option::Some(__value)) => { __w.bool(true); #typed }
                });
                null_arms.push(quote! { Self::#variant(::std::option::Option::None) => true, });
                null_value
                    .get_or_insert_with(|| quote! { Self::#variant(::std::option::Option::None) });
                for (i, j) in &owned[k] {
                    let value = member_value(ty, *j, ctx);
                    decode_arms.push(quote! { #i => Self::#variant(#value) });
                }
            }
            UnionArmKind::Payload(ty) => {
                let dynamic = encode_dynamic(ty, &quote! { __value }, ctx);
                dyn_arms.push(quote! { Self::#variant(__value) => { #dynamic } });
                typed_arms.push(quote! { Self::#variant(__value) => { __w.bool(true); #dynamic } });
                let typed = encode(ty, &quote! { __value }, ctx);
                single_arms.push(quote! { Self::#variant(__value) => { #presence #typed } });
                for (i, j) in &owned[k] {
                    let value = member_value(ty, *j, ctx);
                    decode_arms.push(quote! { #i => Self::#variant(#value) });
                }
            }
            UnionArmKind::Literal(literal) => {
                let LiteralCodec { tag, write, .. } = literal_codec(literal);
                dyn_arms.push(quote! {
                    Self::#variant => { __w.u8(#tag); #write }
                });
                typed_arms.push(quote! {
                    Self::#variant => { __w.bool(true); __w.u8(#tag); #write }
                });
                single_arms.push(quote! { Self::#variant => { #presence #write } });
                if let [(i, _)] = owned[k].as_slice() {
                    decode_arms.push(quote! { #i => Self::#variant });
                }
            }
        }
    }
    let arity = flat.len();
    // A union whose members are all one type for the library is that type:
    // no member index.
    let read_index = if arity == 1 {
        quote! { 0 }
    } else {
        quote! { __r.u32()? }
    };
    let single_encode = (arity == 1).then(|| quote! { match self { #(#single_arms)* } });
    let member_form = quote! {
        __w.u8(crate::baml_bridge::tag::MEMBER);
        __w.u32(crate::baml_bridge::codec::EncodeMember::member(self));
        crate::baml_bridge::codec::EncodeMember::encode_member_value(self, __w);
    };
    // A union whose members are all one type for the library has no
    // member form: its value's own tag. A nullable one's null is tag 0.
    let dyn_body = if arity == 1 {
        quote! { match self { #(#dyn_arms)* } }
    } else if wire_optional {
        quote! {
            if crate::baml_bridge::codec::Nullable::is_null(self) {
                __w.u8(crate::baml_bridge::tag::NULL);
            } else {
                #member_form
            }
        }
    } else {
        member_form.clone()
    };
    let (encode_body, decode_body, union_impl) = if wire_optional {
        let null_value = null_value.expect("a wire-optional union has a nullable member");
        (
            single_encode.unwrap_or_else(|| {
                quote! {
                    if crate::baml_bridge::codec::Nullable::is_null(self) {
                        __w.bool(false);
                    } else {
                        __w.bool(true);
                        #member_form
                    }
                }
            }),
            quote! {
                if __r.bool()? {
                    let __index = #read_index;
                    <Self as crate::baml_bridge::codec::DecodeMember>::decode_member(__index, __r)
                } else {
                    ::std::result::Result::Ok(#null_value)
                }
            },
            quote! {
                impl #impl_generics crate::baml_bridge::codec::Nullable for #ident #ty_generics {
                    fn null_value() -> Self {
                        #null_value
                    }
                    #[allow(unreachable_patterns)]
                    fn is_null(&self) -> bool {
                        match self {
                            #(#null_arms)*
                            _ => false,
                        }
                    }
                }

                impl #impl_generics crate::baml_bridge::codec::Union for #ident #ty_generics {
                    fn encode_present(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                        crate::baml_bridge::codec::Encode::encode(self, __w);
                    }
                    fn decode_present(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                        let __index = #read_index;
                        <Self as crate::baml_bridge::codec::DecodeMember>::decode_member(__index, __r)
                    }
                }
            },
        )
    } else {
        let encode_present = single_encode.is_some().then(|| {
            quote! {
                fn encode_present(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                    __w.bool(true);
                    crate::baml_bridge::codec::Encode::encode(self, __w);
                }
            }
        });
        (
            single_encode.unwrap_or_else(|| quote! { #member_form }),
            quote! {
                let __index = #read_index;
                <Self as crate::baml_bridge::codec::DecodeMember>::decode_member(__index, __r)
            },
            quote! {
                impl #impl_generics crate::baml_bridge::codec::Union for #ident #ty_generics {
                    #encode_present
                    fn decode_present(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                        let __index = #read_index;
                        <Self as crate::baml_bridge::codec::DecodeMember>::decode_member(__index, __r)
                    }
                }
            },
        )
    };
    quote! {
        impl #impl_generics crate::baml_bridge::codec::EncodeDynamic for #ident #ty_generics {
            /// Self-describing, the member is named too (tag 16): the value
            /// alone does not always say it (`[]` under `int[] | string[]`).
            fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                #refuse_encode
                #dyn_body
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Encode for #ident #ty_generics {
            const NULLABLE: bool = #wire_optional;
            /// From host to library a union names its member (tag 16 and the
            /// index in its flat member list, after its own presence byte when
            /// a member is nullable).
            fn encode(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                #refuse_encode
                #encode_body
            }
        }

        impl #impl_generics crate::baml_bridge::codec::FromDynamic for #ident #ty_generics {
            fn from_dynamic(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __start = __r.position();
                // The library names the member where the declared type is
                // this union (tag 16, the index, the member's typed form);
                // otherwise the first arm the value is.
                if __r.u8()? == crate::baml_bridge::tag::MEMBER {
                    let __index = __r.u32()?;
                    return <Self as crate::baml_bridge::codec::DecodeMember>::decode_member(__index, __r)
                        .map(::std::option::Option::Some);
                }
                #(#from_dyn_arms)*
                ::std::result::Result::Ok(::std::option::Option::None)
            }
        }

        impl #impl_generics crate::baml_bridge::codec::EncodeMember for #ident #ty_generics {
            #[allow(unreachable_patterns, unused_variables)]
            fn member(&self) -> ::core::primitive::u32 {
                let __number = match self { #(#member_arms)* };
                #remap_member
            }
            #[allow(unreachable_patterns, unused_variables)]
            fn encode_member_value(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                match self { #(#member_value_arms)* }
            }
        }

        impl #impl_generics crate::baml_bridge::codec::Decode for #ident #ty_generics {
            const NULLABLE: bool = #wire_optional;
            fn decode(__r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                #decode_body
            }
        }

        impl #impl_generics crate::baml_bridge::codec::DecodeMember for #ident #ty_generics {
            #[allow(unused_variables)]
            fn decode_member(__index: ::core::primitive::u32, __r: &mut crate::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                #refuse_decode
                #remap_decode
                ::std::result::Result::Ok(match __index {
                    #(#decode_arms,)*
                    __index => return ::std::result::Result::Err(crate::baml_bridge::DecodeError::InvalidUnionOptionIndex {
                        union: #name,
                        index: __index,
                        arm_count: #arity,
                    }),
                })
            }
        }

        #union_impl

        impl #impl_generics crate::baml_bridge::codec::BamlType for #ident #ty_generics {
            fn baml_type() -> crate::baml_bridge::serde_json::Value {
                crate::baml_bridge::union_type(::std::vec![#(#written_member_types),*])
            }
        }
    }
}

// ───────────── functions ─────────────

/// One parameter of a native binding.
pub(crate) struct Param<'a> {
    pub(crate) ident: proc_macro2::Ident,
    pub(crate) baml_name: &'a str,
    pub(crate) ty: &'a Ty,
    pub(crate) has_default: bool,
    /// How the binding holds it: `&param` for a plain value, a `Borrow`
    /// call for a class parameter, the converted union value for a union.
    pub(crate) value: TokenStream,
}

/// The direct and options-taking bodies of a native binding in the configured
/// [`crate::ClientMode`].
pub(crate) struct Bodies {
    pub(crate) call: TokenStream,
    pub(crate) call_with: TokenStream,
}

/// The bodies of a function's bindings: register the function in the table,
/// then encode, call and decode.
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
    // A method of a generic class takes `self` as `Class<T, …>`.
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

    // An argument is used under its own name: the generator's names in the
    // closures (`__w`, `__r`, `__item`, ...) carry the `__` prefix and never
    // end in `_`. A parameter that is held differently than it is passed
    // (`&x`, a borrow, a converted union) is shadowed by that value; one whose
    // name starts with `__` is bound under that name with `_` appended, so it
    // cannot meet a name of the generator's.
    let mut used_locals: std::collections::HashSet<String> =
        params.iter().map(|q| q.ident.to_string()).collect();
    let mut local = |p: &Param<'_>| {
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
    // The call's options (timeout, cancel tokens), from `BamlOptions`.
    let call_options = quote::format_ident!("__baml_call_options");
    let mut binds = Vec::new();
    let mut writes = Vec::new();
    if let Some((_, value)) = &receiver {
        writes.push(quote! {
            __w.present();
            crate::baml_bridge::codec::Encode::encode(#value, __w);
        });
    }
    for p in params {
        let name = p.baml_name;
        let arg = local(p);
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
            // A Rust closure: registered as a host function for this call.
            writes.push(quote! { __w.present(); __w.host_fn(#arg); });
            continue;
        }
        if p.has_default {
            let inner = encode(p.ty, &quote! { __set }, ctx);
            writes.push(quote! {
                match #arg {
                    crate::baml_bridge::OptionalArg::Unset => __w.absent(),
                    crate::baml_bridge::OptionalArg::Set(__set) => { __w.present(); #inner }
                }
                #check
            });
        } else {
            let inner = encode(p.ty, &quote! { #arg }, ctx);
            writes.push(quote! { __w.present(); #inner #check });
        }
    }
    let ret_value = decode(ret, ctx);
    let filtered = throws.and_then(|ty| unions::filter_throws_type(ty, analysis));
    let read_thrown = filtered.as_ref().and_then(|ty| thrown(ty, ctx));
    let thrown_value = read_thrown.unwrap_or_else(|| quote! { ::std::option::Option::None });
    // A nominal result decodes through its own impl, already a `Result`.
    let ret_body = match resolve(ret, analysis) {
        Ty::Class(..) | Ty::Enum(_) | Ty::TypeVar(_) | Ty::AssociatedTypeProjection { .. } => {
            quote! { crate::baml_bridge::codec::Decode::decode(__r) }
        }
        Ty::Union(items)
            if unions::strip_null(items).0.len() >= 2 && !unions::strip_null(items).1 =>
        {
            quote! { crate::baml_bridge::codec::Decode::decode(__r) }
        }
        _ => {
            // `Ok(r.i64()?)` is `r.i64()`.
            let tokens: Vec<proc_macro2::TokenTree> = ret_value.clone().into_iter().collect();
            let simple_try = matches!(tokens.last(), Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == '?')
                && !tokens.iter().any(|t| matches!(t, proc_macro2::TokenTree::Group(g) if g.delimiter() == proc_macro2::Delimiter::Brace))
                && tokens.iter().filter(|t| matches!(t, proc_macro2::TokenTree::Punct(p) if p.as_char() == '?')).count() == 1;
            if simple_try {
                tokens[..tokens.len() - 1].iter().cloned().collect()
            } else {
                quote! { ::std::result::Result::Ok(#ret_value) }
            }
        }
    };
    let args = quote! {
        |__w: &mut crate::baml_bridge::Writer<'_>| -> ::std::result::Result<(), crate::baml_bridge::ArgumentError> {
            #(#writes)*
            ::std::result::Result::Ok(())
        },
        |__r: &mut crate::baml_bridge::Reader<'_>| #ret_body,
        |__r: &mut crate::baml_bridge::Reader<'_>| ::std::result::Result::Ok(#thrown_value),
    };
    // A generic function is instantiated with the Rust types of its type
    // parameters (class parameters first), once per library generation, and
    // its derived function called.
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

/// Bridge3 ref-returning function bodies: calls `call_ref` / `call_ref_sync`
/// (`TARGET_EXPORT | TARGET_RETURN_HANDLE`), encodes arguments with mixed/handle
/// wire modes (`ARG_HANDLE` / `ARG_MIXED`), and decodes `Ref(T)` results.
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
    let mut writes = Vec::new();
    if let Some((_, value, is_ref_handle)) = &receiver {
        if *is_ref_handle {
            writes.push(quote! {
                crate::baml_bridge::EncodeMixed::encode_arg(#value, __w);
            });
        } else {
            writes.push(quote! {
                __w.present();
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

    let ret_body = crate::bridge3::decode_ref_typed_expr(ret, ctx);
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
            #(#writes)*
            ::std::result::Result::Ok(())
        },
        |__r: &mut crate::baml_bridge::Reader<'_>| #ret_body,
        |__r: &mut crate::baml_bridge::Reader<'_>| #thrown_body,
    };

    let is_async = analysis.client_mode == crate::ClientMode::Async;
    let call_method = if is_async {
        quote! { call_ref }
    } else {
        quote! { call_ref_sync }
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

/// One parameter of a Bridge3 ref-returning binding.
pub(crate) struct RefParam<'a> {
    pub(crate) baml_name: &'a str,
    pub(crate) ty: &'a Ty,
    pub(crate) has_default: bool,
    pub(crate) encode_arg: TokenStream,
}

// ───────────── crate files ─────────────

/// `src/_native.rs`: the program tables and the library slot.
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

            /// Load the BAML library now, to surface a missing library at a
            /// predictable point. A function or type of this SDK that does not
            /// match the library fails on its own when used, with the reason;
            /// `library_handle()?.link_errors()` lists every such one.
            ///
            /// Optional: every generated function loads it on first call.
            /// The library is looked for in the path set by the environment
            /// variable this SDK names (see [`library_path`]), else next to the
            /// executable.
            pub fn init() -> ::std::result::Result<(), crate::baml_bridge::Error> {
                LIBRARY.init().map_err(crate::baml_bridge::Error::Sdk)
            }

            /// Load the BAML library from `path` (a file built by
            /// `baml build --shared` from the same sources as this SDK).
            /// Fails when the library is already loaded from another path; a
            /// failed earlier load is tried again from `path`.
            pub fn init_with_path(path: impl ::std::convert::AsRef<::std::path::Path>) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                LIBRARY.init_with_path(path.as_ref()).map_err(crate::baml_bridge::Error::Sdk)
            }

            /// Load the BAML library with custom runtime and sysop configuration
            /// (path, worker count, max calls, static env overrides, HTTP/env/raw
            /// sysop handlers, and capability policies). Must be called before
            /// any BAML function runs.
            pub fn init_with_config(config: crate::baml_bridge::InitConfig) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                LIBRARY.init_with_config(config).map_err(crate::baml_bridge::Error::Sdk)
            }

            /// Where the BAML library is looked for when none is loaded yet.
            pub fn library_path() -> ::std::path::PathBuf {
                LIBRARY.path()
            }

            /// The loaded library, for counters and diagnostics.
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

/// The root items the native back end declares in place of the bridge's
/// invocation facade: `BamlOptions` with the per-call timeout.
pub(crate) fn root_items(analysis: &Analysis) -> TokenStream {
    // `cancel(token)` as today, when the program has `baml.spawn.CancelToken`
    // (every program does, through the standard library).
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
                /// A token as the options of a call through a function value.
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
        /// The embedded BAML native runtime this SDK calls into (self-contained,
        /// with no external BAML crate dependency).
        #[allow(dead_code, unused_imports, clippy::all)]
        pub mod baml_bridge;

        /// Per-call options: a timeout and a cancel token.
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
        /// The options of a call (and of a call through a function value).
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

/// Every native skip reason a function signature can have, or `None` when
/// the function can be generated.
pub(crate) fn function_skip(
    function: &baml_sdkgen_types::Function,
    local: bool,
    is_method: bool,
    receiver_generic: bool,
    analysis: &Analysis,
) -> Option<String> {
    // A function of another package is generated: it is callable when the
    // library exports it (`baml.spawn.CancelToken` by default), and says
    // "not available natively" otherwise.
    let _ = (local, is_method, receiver_generic);
    for arg in &function.arguments {
        // A callback: a whole parameter of a function type.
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
    // A function value: the whole result of a function type.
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

/// Whether a function type can cross whole: the library checks every value
/// against an exact function type, so no parameter is optional and nothing
/// in it is a type parameter, a function or a future (a function type
/// written without `throws` is fine: its effect is the caller's). A
/// callback (`host`) also returns a value Rust can send.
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
        Ty::Never => Ok(()),
        // The effect of a function type without `throws` (generic functions
        // are skipped before this).
        Ty::TypeVar(_) => Ok(()),
        other => {
            check(other, analysis).map_err(|u| format!("the function type's throws: {}", u.reason))
        }
    }
}

/// Whether a type holds a function value at any depth (through aliases,
/// containers and class fields): a function type with one in its signature
/// is not exact for the library.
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

/// How a literal union member reads and writes itself in the self-describing
/// form, and its `describe` type.
struct LiteralCodec {
    /// Its tag (`tag::STRING`, `tag::INT`, ...).
    tag: TokenStream,
    /// Writing its value after the tag (and its typed form alone).
    write: TokenStream,
    /// Whether the value after the tag is it.
    read_is: TokenStream,
    /// Its type, as `describe` writes it.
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
                tag: quote! { crate::baml_bridge::tag::STRING },
                write: quote! { __w.str(#value); },
                read_is: quote! { __r.string()? == #value },
                type_json: json(quote! { #value }),
            }
        }
        baml_base::Literal::Int(value) => LiteralCodec {
            tag: quote! { crate::baml_bridge::tag::INT },
            write: quote! { __w.i64(#value); },
            read_is: quote! { __r.i64()? == #value },
            type_json: json(quote! { #value }),
        },
        baml_base::Literal::Bool(value) => LiteralCodec {
            tag: quote! { crate::baml_bridge::tag::BOOL },
            write: quote! { __w.bool(#value); },
            read_is: if *value {
                quote! { __r.bool()? }
            } else {
                quote! { !__r.bool()? }
            },
            type_json: json(quote! { #value }),
        },
        baml_base::Literal::Float(text) => {
            let value = text.parse::<f64>().unwrap_or(f64::NAN);
            LiteralCodec {
                tag: quote! { crate::baml_bridge::tag::FLOAT },
                write: quote! { __w.f64(#value); },
                read_is: quote! { __r.f64()?.to_bits() == #value.to_bits() },
                type_json: json(quote! { #value }),
            }
        }
        // `unions::shape_error` keeps bigint literal members out.
        baml_base::Literal::Bigint(_) => unreachable!("a bigint literal is never a union arm"),
    }
}

/// The native codecs of a recursive alias's struct (`pub struct Nested(pub
/// Vec<Nested>)`): its body's, with the alias's own references inside it
/// self-describing, as the library describes them.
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
        let encode_dynamic_body = encode_dynamic(body, &quote! { &self.0 }, ctx);
        let baml_type_body = type_json(body, ctx.analysis);
        let Ok(rust_body) = translate_ty::translate(body, ctx) else {
            return TokenStream::new();
        };
        quote! {
            impl #ident {
                /// The value self-describing, as the library reads the
                /// alias's reference to itself.
                #[doc(hidden)]
                pub fn __encode_plain(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                    if !__w.enter() {
                        return;
                    }
                    #encode_dynamic_body
                    __w.leave();
                }
            }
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
                    self.__encode_plain(__w);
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
        }
    })
}

/// A recursive alias's reference to itself, written self-describing
/// without the member form: its enum's (or struct's) plain encoder; `null`
/// itself when the alias is an optional of its union.
fn plain_encode(name: &Name, place: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let path = translate_ty::type_path(name, analysis);
    if analysis.is_newtype_alias(name) {
        return quote! { #path::__encode_plain(#place, __w); };
    }
    let Some(Ty::Union(items)) = analysis.recursive_body(name) else {
        return quote! { #path::__encode_plain(#place, __w); };
    };
    let leaf = analysis.names.module_path(name);
    let nullable = ctx.unions.flat(items).is_some_and(|flat| flat.nullable);
    let Some(union_enum) = ctx.unions.lookup(leaf, items) else {
        return quote! { #path::__encode_plain(#place, __w); };
    };
    let enum_ident = idents::ident(&union_enum.rust_name);
    let mods = leaf.iter().map(|segment| idents::ident(segment));
    let enum_path = quote! { crate::#(#mods::)*#enum_ident };
    if nullable {
        quote! {
            match ::std::option::Option::as_ref(#place) {
                ::std::option::Option::Some(__plain) => #enum_path::__encode_plain(__plain, __w),
                ::std::option::Option::None => __w.u8(crate::baml_bridge::tag::NULL),
            }
        }
    } else {
        quote! { #enum_path::__encode_plain(#place, __w); }
    }
}

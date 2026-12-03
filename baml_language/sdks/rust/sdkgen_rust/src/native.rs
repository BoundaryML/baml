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
//! `baml_bridge`, so every `::baml_bridge::…` path below resolves to it.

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
    type_index: HashMap<Name, usize>,
    /// (qualified library name, shape) per called function, by number.
    functions: RefCell<Vec<(String, String)>>,
    /// Fields of every class crossing by its fields, and the variants of
    /// every enum, for shapes.
    class_fields: HashMap<Name, Vec<ClassProperty>>,
    enum_variants: HashMap<Name, Vec<String>>,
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
                    class.crossing == ClassCrossing::Fields
                }
                Some(baml_sdkgen_types::Symbol::Enum(_)) => true,
                _ => false,
            })
            .collect();
        names.sort();
        let mut tables = Tables::default();
        for (name, symbol) in pool {
            match symbol {
                baml_sdkgen_types::Symbol::Class(class)
                    if class.crossing == ClassCrossing::Fields =>
                {
                    tables
                        .class_fields
                        .insert(name.clone(), class.properties.clone());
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
        }
        tables
    }

    fn type_number(&self, name: &Name) -> usize {
        *self
            .type_index
            .get(name)
            .unwrap_or_else(|| panic!("native back end: `{name}` has no type number"))
    }

    fn add_function(&self, name: String, shape: String) -> usize {
        let mut functions = self.functions.borrow_mut();
        functions.push((name, shape));
        functions.len() - 1
    }
}

/// The name the library reports for a function, class or enum: the
/// qualified name without the root package (`ns.Name`), and with the
/// package for any other (`baml.time.Duration`).
pub(crate) fn library_name(name: &Name) -> String {
    name.display_name().to_string()
}

fn unsupported(reason: impl Into<String>) -> Unsupported {
    Unsupported {
        reason: format!("native back end: {}", reason.into()),
    }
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

/// Whether a type can cross on the native back end.
pub(crate) fn check(ty: &Ty, analysis: &Analysis) -> Result<(), Unsupported> {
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
        | Ty::Enum(_)
        | Ty::EnumVariant(..) => Ok(()),
        Ty::List(inner) => check(inner, analysis),
        Ty::Map { key, value } => {
            check(key, analysis)?;
            check(value, analysis)
        }
        Ty::Tuple(items) | Ty::Union(items) => items.iter().try_for_each(|t| check(t, analysis)),
        Ty::Class(name, args) => {
            if !args.is_empty() {
                return Err(unsupported(format!("generic class `{name}`")));
            }
            match analysis.crossing(name) {
                Some(ClassCrossing::Fields) | None => Ok(()),
                Some(other) => Err(unsupported(format!(
                    "`{name}` crosses as {other:?}, which needs a handle; the library has none yet"
                ))),
            }
        }
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => Err(unsupported(
            "`json` (a recursive alias) has no form in the library's byte format yet",
        )),
        Ty::TypeAlias(name) => Err(unsupported(format!("recursive alias `{name}`"))),
        Ty::Media(kind) => Err(unsupported(format!(
            "media ({kind}) does not compile natively yet"
        ))),
        Ty::Function { .. } => Err(unsupported("functions as values need handles")),
        Ty::Future(..) => Err(unsupported("futures need handles")),
        Ty::Interface(..) => Err(unsupported("interfaces")),
        Ty::TypeVar(v) => Err(unsupported(format!(
            "type parameter `{}` (generics are not supported yet)",
            v.as_str()
        ))),
        Ty::Type | Ty::Resource | Ty::PromptAst | Ty::Never => {
            Err(unsupported(format!("`{ty}` needs a handle")))
        }
    }
}

// ───────────── shapes ─────────────

/// The signature shape the runtime compares with the library's `describe`
/// at load time (see `baml_native::library::shape`, which writes the same
/// grammar from the library's side).
pub(crate) fn function_shape(params: &[(&Ty, bool)], ret: &Ty, analysis: &Analysis) -> String {
    let mut out = String::from("(");
    for (i, (ty, has_default)) in params.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if *has_default {
            out.push('?');
        }
        write_shape(&mut out, ty, analysis, 0);
    }
    out.push_str(")->");
    write_shape(&mut out, ret, analysis, 0);
    out
}

fn write_shape(out: &mut String, ty: &Ty, analysis: &Analysis, depth: usize) {
    match resolve(ty, analysis) {
        Ty::Int => out.push_str("int"),
        Ty::Float => out.push_str("float"),
        Ty::Bool => out.push_str("bool"),
        Ty::Null => out.push_str("null"),
        Ty::String => out.push_str("string"),
        Ty::Uint8Array => out.push_str("bytes"),
        Ty::Bigint => out.push_str("bigint"),
        Ty::Literal(..) => out.push_str("lit"),
        Ty::Unknown => out.push_str("unknown"),
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            let _ = write!(out, "{}", library_name(name));
            let variants = analysis
                .native
                .enum_variants
                .get(name)
                .map(|v| v.join(","))
                .unwrap_or_default();
            let _ = write!(out, "#({variants})");
        }
        Ty::Class(name, _) => {
            let _ = write!(out, "{}", library_name(name));
            if depth < 4
                && let Some(fields) = analysis.native.class_fields.get(name)
            {
                out.push('{');
                for (i, field) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    let _ = write!(out, "{}:", field.name);
                    write_shape(out, &field.ty, analysis, depth + 1);
                }
                out.push('}');
            }
        }
        Ty::List(inner) => {
            write_shape(out, inner, analysis, depth);
            out.push_str("[]");
        }
        Ty::Map { key, value } => {
            out.push_str("map<");
            write_shape(out, key, analysis, depth);
            out.push(',');
            write_shape(out, value, analysis, depth);
            out.push('>');
        }
        Ty::Tuple(items) => {
            out.push('(');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_shape(out, item, analysis, depth);
            }
            out.push(')');
        }
        Ty::Union(items) => {
            let (arms, had_null) = unions::strip_null(items);
            let inner = |out: &mut String| match arms.as_slice() {
                [] => out.push_str("null"),
                [only] => write_shape(out, only, analysis, depth),
                arms => {
                    out.push('<');
                    for (i, arm) in arms.iter().enumerate() {
                        if i > 0 {
                            out.push('|');
                        }
                        write_shape(out, arm, analysis, depth);
                    }
                    out.push('>');
                }
            };
            inner(out);
            if had_null && !arms.is_empty() {
                out.push('?');
            }
        }
        other => {
            let _ = write!(out, "!{other}");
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
pub(crate) fn encode(ty: &Ty, place: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let v = deref(place);
    match resolve(ty, analysis) {
        Ty::Int => quote! { w.i64(#v); },
        Ty::Float => quote! { w.f64(#v); },
        Ty::Bool => quote! { w.bool(#v); },
        Ty::String => quote! { w.str(#place); },
        Ty::Uint8Array => quote! { w.bytes(#place); },
        Ty::Bigint => quote! { w.bigint(#place); },
        Ty::Null | Ty::Literal(..) => quote! { let _ = #place; },
        Ty::Unknown => quote! { ::baml_bridge::encode_dynamic(#place, w); },
        Ty::Class(..) | Ty::Enum(_) | Ty::EnumVariant(..) => {
            quote! { ::baml_bridge::codec::Encode::encode(#place, w); }
        }
        Ty::List(inner) => {
            let item = encode(inner, &quote! { __item }, ctx);
            let place = recv(place);
            quote! {
                w.count(#place.len());
                for __item in #place.iter() { #item }
            }
        }
        Ty::Map { value, .. } => {
            let item = encode(value, &quote! { __value }, ctx);
            let place = recv(place);
            quote! {
                w.count(#place.len());
                for (__key, __value) in #place.iter() { w.str(__key); #item }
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
                // `T?`: a presence byte, then `T`.
                ([only], true) => {
                    let inner = encode(only, &quote! { __some }, ctx);
                    quote! {
                        match #place {
                            ::std::option::Option::Some(__some) => { w.bool(true); #inner }
                            ::std::option::Option::None => w.bool(false),
                        }
                    }
                }
                ([only], false) => encode(only, place, ctx),
                // A union is self-describing from host to library.
                (_, false) => {
                    quote! { ::baml_bridge::codec::EncodeDynamic::encode_dynamic(#place, w); }
                }
                (_, true) => quote! {
                    match #place {
                        ::std::option::Option::Some(__some) => {
                            w.bool(true);
                            ::baml_bridge::codec::EncodeDynamic::encode_dynamic(__some, w);
                        }
                        ::std::option::Option::None => w.bool(false),
                    }
                },
            }
        }
        other => panic!("native back end: no encoder for `{other}` (checked before emitting)"),
    }
}

/// The typed form, library → host: an expression of the Rust type of `ty`
/// that reads from `r` (inside a function returning `Result<_, DecodeError>`).
pub(crate) fn decode(ty: &Ty, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let expr = match resolve(ty, analysis) {
        Ty::Int => quote! { r.i64()? },
        Ty::Float => quote! { r.f64()? },
        Ty::Bool => quote! { r.bool()? },
        Ty::String => quote! { r.string()? },
        Ty::Uint8Array => quote! { r.bytes()? },
        Ty::Bigint => quote! { r.bigint()? },
        Ty::Null => quote! { () },
        Ty::Literal(lit, ..) => literal(lit),
        Ty::Unknown => quote! { ::baml_bridge::decode_dynamic(r)? },
        Ty::Class(..) | Ty::Enum(_) | Ty::EnumVariant(..) => {
            quote! { ::baml_bridge::codec::Decode::decode(r)? }
        }
        Ty::List(inner) => {
            let item = decode(inner, ctx);
            quote! {{
                let __n = r.count()?;
                let mut __items = ::std::vec::Vec::with_capacity(r.capacity(__n));
                for _ in 0..__n { __items.push(#item); }
                __items
            }}
        }
        Ty::Map { value, .. } => {
            let item = decode(value, ctx);
            quote! {{
                let __n = r.count()?;
                let mut __map = ::baml_bridge::Map::with_capacity(r.capacity(__n));
                for _ in 0..__n {
                    let __key = r.string()?;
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
                ([only], true) => {
                    let inner = decode(only, ctx);
                    quote! { if r.bool()? { ::std::option::Option::Some(#inner) } else { ::std::option::Option::None } }
                }
                ([only], false) => decode(only, ctx),
                (_, false) => quote! { ::baml_bridge::codec::Decode::decode(r)? },
                (_, true) => quote! {
                    if r.bool()? {
                        ::std::option::Option::Some(::baml_bridge::codec::Decode::decode(r)?)
                    } else {
                        ::std::option::Option::None
                    }
                },
            }
        }
        other => panic!("native back end: no decoder for `{other}` (checked before emitting)"),
    };
    // A class, enum or union reached through an alias that is boxed at
    // its use site still decodes: `Box<T>` implements `Decode`.
    expr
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
            quote! { <::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#b).unwrap_or_default() }
        }
    }
}

/// The self-describing form, host → library, of `place` (`&T`).
pub(crate) fn encode_dynamic(ty: &Ty, place: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let v = deref(place);
    match resolve(ty, analysis) {
        Ty::Int => quote! { w.u8(::baml_bridge::tag::INT); w.i64(#v); },
        Ty::Float => quote! { w.u8(::baml_bridge::tag::FLOAT); w.f64(#v); },
        Ty::Bool => quote! { w.u8(::baml_bridge::tag::BOOL); w.bool(#v); },
        Ty::String => quote! { w.u8(::baml_bridge::tag::STRING); w.str(#place); },
        Ty::Uint8Array => quote! { w.u8(::baml_bridge::tag::BYTES); w.bytes(#place); },
        Ty::Bigint => quote! { w.u8(::baml_bridge::tag::BIGINT); w.bigint(#place); },
        Ty::Null => quote! { let _ = #place; w.u8(::baml_bridge::tag::NULL); },
        Ty::Literal(lit, ..) => {
            let value = literal(lit);
            match lit {
                baml_base::Literal::String(_) => {
                    quote! { let _ = #place; w.u8(::baml_bridge::tag::STRING); w.str(&#value); }
                }
                baml_base::Literal::Int(_) => {
                    quote! { let _ = #place; w.u8(::baml_bridge::tag::INT); w.i64(#value); }
                }
                baml_base::Literal::Bool(_) => {
                    quote! { let _ = #place; w.u8(::baml_bridge::tag::BOOL); w.bool(#value); }
                }
                baml_base::Literal::Float(_) => {
                    quote! { let _ = #place; w.u8(::baml_bridge::tag::FLOAT); w.f64(#value); }
                }
                baml_base::Literal::Bigint(_) => {
                    quote! { let _ = #place; w.u8(::baml_bridge::tag::BIGINT); w.bigint(&#value); }
                }
            }
        }
        Ty::Unknown => quote! { ::baml_bridge::encode_dynamic(#place, w); },
        Ty::Class(..) | Ty::Enum(_) | Ty::EnumVariant(..) => {
            quote! { ::baml_bridge::codec::EncodeDynamic::encode_dynamic(#place, w); }
        }
        Ty::List(inner) => {
            let item = encode_dynamic(inner, &quote! { __item }, ctx);
            let place = recv(place);
            quote! {
                w.u8(::baml_bridge::tag::LIST);
                w.count(#place.len());
                for __item in #place.iter() { #item }
            }
        }
        Ty::Map { value, .. } => {
            let item = encode_dynamic(value, &quote! { __value }, ctx);
            let place = recv(place);
            quote! {
                w.u8(::baml_bridge::tag::MAP);
                w.count(#place.len());
                for (__key, __value) in #place.iter() {
                    w.u8(::baml_bridge::tag::STRING);
                    w.str(__key);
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
            quote! { w.u8(::baml_bridge::tag::TUPLE); w.count(#count); #(#parts)* }
        }
        Ty::Union(items) => {
            let (arms, had_null) = unions::strip_null(items);
            match (arms.as_slice(), had_null) {
                ([], _) => quote! { let _ = #place; w.u8(::baml_bridge::tag::NULL); },
                ([only], true) => {
                    let inner = encode_dynamic(only, &quote! { __some }, ctx);
                    quote! {
                        match #place {
                            ::std::option::Option::Some(__some) => { #inner }
                            ::std::option::Option::None => w.u8(::baml_bridge::tag::NULL),
                        }
                    }
                }
                ([only], false) => encode_dynamic(only, place, ctx),
                (_, false) => {
                    quote! { ::baml_bridge::codec::EncodeDynamic::encode_dynamic(#place, w); }
                }
                (_, true) => quote! {
                    match #place {
                        ::std::option::Option::Some(__some) => {
                            ::baml_bridge::codec::EncodeDynamic::encode_dynamic(__some, w);
                        }
                        ::std::option::Option::None => w.u8(::baml_bridge::tag::NULL),
                    }
                },
            }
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
    let analysis = ctx.analysis;
    let tables = &analysis.native;
    let read = |tag: TokenStream, value: TokenStream| {
        quote! {
            if r.u8()? == #tag { ::std::option::Option::Some(#value) } else { ::std::option::Option::None }
        }
    };
    Some(match resolve(ty, analysis) {
        Ty::Class(name, _) if analysis.crossing(name) == Some(ClassCrossing::Fields) => {
            let k = tables.type_number(name);
            quote! {
                if r.u8()? == ::baml_bridge::tag::INSTANCE && {
                    let __id = r.u32()?;
                    r.sdk_type(__id) == ::std::option::Option::Some(#k)
                } {
                    ::std::option::Option::Some(::baml_bridge::codec::Decode::decode(r)?)
                } else {
                    ::std::option::Option::None
                }
            }
        }
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            let k = tables.type_number(name);
            quote! {
                if r.u8()? == ::baml_bridge::tag::ENUM && {
                    let __id = r.u32()?;
                    r.sdk_type(__id) == ::std::option::Option::Some(#k)
                } {
                    ::std::option::Option::Some(::baml_bridge::codec::Decode::decode(r)?)
                } else {
                    ::std::option::Option::None
                }
            }
        }
        Ty::String => read(
            quote! { ::baml_bridge::tag::STRING },
            quote! { r.string()? },
        ),
        Ty::Int => read(quote! { ::baml_bridge::tag::INT }, quote! { r.i64()? }),
        Ty::Float => read(quote! { ::baml_bridge::tag::FLOAT }, quote! { r.f64()? }),
        Ty::Bool => read(quote! { ::baml_bridge::tag::BOOL }, quote! { r.bool()? }),
        Ty::Union(items) => {
            let (arms, _) = unions::strip_null(items);
            match arms.as_slice() {
                [only] => return thrown(only, ctx),
                arms => {
                    let union_enum = ctx.unions.lookup(ctx.leaf, arms)?;
                    let tries = union_enum.arms.iter().filter_map(|arm| {
                        let variant = idents::ident(&arm.variant);
                        Some(match &arm.kind {
                            UnionArmKind::Payload(arm_ty) => {
                                let read = thrown(arm_ty, ctx)?;
                                quote! {
                                    r.seek(__start);
                                    let __read = #read;
                                    if let ::std::option::Option::Some(__v) = __read {
                                        break ::std::option::Option::Some(Self_::#variant(__v));
                                    }
                                }
                            }
                            UnionArmKind::StringLiteral(value) => {
                                let value = value.as_str();
                                quote! {
                                    r.seek(__start);
                                    if r.u8()? == ::baml_bridge::tag::STRING && r.string()? == #value {
                                        break ::std::option::Option::Some(Self_::#variant);
                                    }
                                }
                            }
                        })
                    });
                    let path = union_path(union_enum, ctx);
                    quote! {
                        {
                            type Self_ = #path;
                            let __start = r.position();
                            #[allow(clippy::never_loop)]
                            loop {
                                #(#tries)*
                                break ::std::option::Option::None::<Self_>;
                            }
                        }
                    }
                }
            }
        }
        _ => return None,
    })
}

fn union_path(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> TokenStream {
    let ident = idents::ident(&union_enum.rust_name);
    let mods = ctx.leaf.iter().map(|seg| idents::ident(seg));
    quote! { crate::#(#mods::)*#ident }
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
    let mut encodes = Vec::new();
    let mut decodes = Vec::new();
    for prop in properties {
        let field = idents::ident(analysis.names.field(name, &prop.name));
        encodes.push(encode(&prop.ty, &quote! { &self.#field }, field_ctx));
        let value = decode(&prop.ty, field_ctx);
        decodes.push(quote! { #field: #value });
    }
    let (w, r) = if properties.is_empty() {
        (quote! { _w }, quote! { _r })
    } else {
        (quote! { w }, quote! { r })
    };
    quote! {
        impl ::baml_bridge::codec::Encode for #ident {
            #[allow(unused_variables)]
            fn encode(&self, #w: &mut ::baml_bridge::Writer<'_>) {
                #(#encodes)*
            }
        }

        impl ::baml_bridge::codec::Decode for #ident {
            #[allow(unused_variables)]
            fn decode(#r: &mut ::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, ::baml_bridge::DecodeError> {
                ::std::result::Result::Ok(Self { #(#decodes,)* })
            }
        }

        impl ::baml_bridge::codec::EncodeDynamic for #ident {
            fn encode_dynamic(&self, w: &mut ::baml_bridge::Writer<'_>) {
                w.u8(::baml_bridge::tag::INSTANCE);
                let __id = w.type_id(#k);
                w.u32(__id);
                ::baml_bridge::codec::Encode::encode(self, w);
            }
        }
    }
}

/// The codec impls of an enum: the variant's index in declaration order.
pub(crate) fn enum_impls(name: &Name, enum_: &Enum, analysis: &Analysis) -> TokenStream {
    let fqn = name.to_string();
    let ident = idents::ident(analysis.names.type_name(name));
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
        quote! { w.u32(match self { #(#encode_arms,)* }); }
    };
    quote! {
        impl ::baml_bridge::codec::Encode for #ident {
            #[allow(unused_variables)]
            fn encode(&self, w: &mut ::baml_bridge::Writer<'_>) {
                #encode_body
            }
        }

        impl ::baml_bridge::codec::Decode for #ident {
            fn decode(r: &mut ::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, ::baml_bridge::DecodeError> {
                match r.u32()? {
                    #(#decode_arms,)*
                    index => ::std::result::Result::Err(::baml_bridge::DecodeError::UnknownEnumVariant {
                        enum_fqn: #fqn,
                        index,
                    }),
                }
            }
        }

        impl ::baml_bridge::codec::EncodeDynamic for #ident {
            fn encode_dynamic(&self, w: &mut ::baml_bridge::Writer<'_>) {
                w.u8(::baml_bridge::tag::ENUM);
                let __id = w.type_id(#k);
                w.u32(__id);
                ::baml_bridge::codec::Encode::encode(self, w);
            }
        }
    }
}

/// The codec impls of a synthesized union enum. From host to library a
/// union is self-describing (its member's own form); from library to host
/// it is the member's index, in the order the library lists, then the
/// member's typed form. The load-time shape check guarantees that order is
/// the arm order here.
pub(crate) fn union_impls(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> TokenStream {
    // A union with a member the library cannot carry only appears in
    // signatures the native back end skipped: it gets no codecs.
    if union_enum.arms.iter().any(|arm| match &arm.kind {
        UnionArmKind::Payload(ty) => check(ty, ctx.analysis).is_err(),
        UnionArmKind::StringLiteral(_) => false,
    }) {
        return TokenStream::new();
    }
    let ident = idents::ident(&union_enum.rust_name);
    let name = union_enum.rust_name.as_str();
    let arity = union_enum.arms.len();
    let mut dyn_arms = Vec::new();
    let mut typed_arms = Vec::new();
    let mut decode_arms = Vec::new();
    for (index, arm) in union_enum.arms.iter().enumerate() {
        let variant = idents::ident(&arm.variant);
        let index = u32::try_from(index).expect("union arity fits u32");
        match &arm.kind {
            UnionArmKind::Payload(ty) => {
                let dynamic = encode_dynamic(ty, &quote! { __value }, ctx);
                dyn_arms.push(quote! { Self::#variant(__value) => { #dynamic } });
                let typed = encode(ty, &quote! { __value }, ctx);
                typed_arms.push(quote! { Self::#variant(__value) => { #typed } });
                let value = decode(ty, ctx);
                decode_arms.push(quote! { #index => Self::#variant(#value) });
            }
            UnionArmKind::StringLiteral(value) => {
                let value = value.as_str();
                dyn_arms.push(quote! {
                    Self::#variant => { w.u8(::baml_bridge::tag::STRING); w.str(#value); }
                });
                typed_arms.push(quote! { Self::#variant => {} });
                decode_arms.push(quote! { #index => Self::#variant });
            }
        }
    }
    quote! {
        impl ::baml_bridge::codec::EncodeDynamic for #ident {
            fn encode_dynamic(&self, w: &mut ::baml_bridge::Writer<'_>) {
                match self { #(#dyn_arms)* }
            }
        }

        impl ::baml_bridge::codec::Encode for #ident {
            /// Unions are sent self-describing; this typed form exists for
            /// completeness (a union nested where the library expects the
            /// typed form is still self-describing from host to library).
            fn encode(&self, w: &mut ::baml_bridge::Writer<'_>) {
                ::baml_bridge::codec::EncodeDynamic::encode_dynamic(self, w);
            }
        }

        impl ::baml_bridge::codec::Decode for #ident {
            fn decode(r: &mut ::baml_bridge::Reader<'_>) -> ::std::result::Result<Self, ::baml_bridge::DecodeError> {
                ::std::result::Result::Ok(match r.u32()? {
                    #(#decode_arms,)*
                    index => return ::std::result::Result::Err(::baml_bridge::DecodeError::InvalidUnionOptionIndex {
                        union: #name,
                        index,
                        arm_count: #arity,
                    }),
                })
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

/// The `(sync body, async body, timeout-taking sync body, async body)` of a
/// native binding.
pub(crate) struct Bodies {
    pub(crate) sync: TokenStream,
    pub(crate) async_: TokenStream,
    pub(crate) sync_with: TokenStream,
    pub(crate) async_with: TokenStream,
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
    ctx: &TyCtx<'_>,
) -> Bodies {
    let analysis = ctx.analysis;
    let receiver_ty = receiver
        .as_ref()
        .map(|(class, _)| Ty::Class((*class).clone(), Box::new([])));
    let mut shape_params: Vec<(&Ty, bool)> = Vec::new();
    if let Some(ty) = &receiver_ty {
        shape_params.push((ty, false));
    }
    shape_params.extend(params.iter().map(|p| (p.ty, p.has_default)));
    let shape = function_shape(&shape_params, ret, analysis);
    let number = analysis.native.add_function(library_fqn.to_string(), shape);

    let mut writes = Vec::new();
    if let Some((_, value)) = &receiver {
        writes.push(quote! {
            w.present();
            ::baml_bridge::codec::Encode::encode(#value, w);
        });
    }
    for p in params {
        let name = p.baml_name;
        let check = quote! {
            if let ::std::option::Option::Some(error) = w.take_error() {
                return ::std::result::Result::Err(::baml_bridge::ArgumentError {
                    name: ::std::string::String::from(#name),
                    error,
                });
            }
        };
        if p.has_default {
            let inner = encode(p.ty, &quote! { __set }, ctx);
            let ident = &p.ident;
            writes.push(quote! {
                match &#ident {
                    ::baml_bridge::OptionalArg::Unset => w.absent(),
                    ::baml_bridge::OptionalArg::Set(__set) => { w.present(); #inner }
                }
                #check
            });
        } else {
            let inner = encode(p.ty, &p.value, ctx);
            writes.push(quote! { w.present(); #inner #check });
        }
    }
    let ret_value = decode(ret, ctx);
    let filtered = throws.and_then(|ty| unions::filter_throws_type(ty, analysis));
    let read_thrown = filtered.as_ref().and_then(|ty| thrown(ty, ctx));
    let thrown_r = match &read_thrown {
        Some(_) => quote! { r },
        None => quote! { _r },
    };
    let thrown_value = read_thrown.unwrap_or_else(|| quote! { ::std::option::Option::None });
    let ret_r = if matches!(resolve(ret, analysis), Ty::Null | Ty::Literal(..))
        || matches!(resolve(ret, analysis), Ty::Union(items) if unions::strip_null(items).0.is_empty())
    {
        quote! { _r }
    } else {
        quote! { r }
    };
    let w = if writes.is_empty() {
        quote! { _w }
    } else {
        quote! { w }
    };
    // A nominal result decodes through its own impl, already a `Result`.
    let ret_body = match resolve(ret, analysis) {
        Ty::Class(..) | Ty::Enum(_) | Ty::EnumVariant(..) => {
            quote! { ::baml_bridge::codec::Decode::decode(r) }
        }
        Ty::Union(items)
            if unions::strip_null(items).0.len() >= 2 && !unions::strip_null(items).1 =>
        {
            quote! { ::baml_bridge::codec::Decode::decode(r) }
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
        |#w: &mut ::baml_bridge::Writer<'_>| -> ::std::result::Result<(), ::baml_bridge::ArgumentError> {
            #(#writes)*
            ::std::result::Result::Ok(())
        },
        |#ret_r: &mut ::baml_bridge::Reader<'_>| #ret_body,
        |#thrown_r: &mut ::baml_bridge::Reader<'_>| ::std::result::Result::Ok(#thrown_value),
    };
    let sync = quote! {
        #(#converts)*
        crate::_native::library()
            .map_err(::baml_bridge::Error::Sdk)?
            .call_sync(#number, 0, #args)
    };
    let async_ = quote! {
        #(#converts)*
        crate::_native::library()
            .map_err(::baml_bridge::Error::Sdk)?
            .call(#number, 0, #args)
            .await
    };
    let sync_with = quote! {
        #(#converts)*
        let __timeout = ::std::convert::Into::<crate::BamlOptions>::into(#control).timeout_ms_value();
        crate::_native::library()
            .map_err(::baml_bridge::Error::Sdk)?
            .call_sync(#number, __timeout, #args)
    };
    let async_with = quote! {
        #(#converts)*
        let __timeout = ::std::convert::Into::<crate::BamlOptions>::into(#control).timeout_ms_value();
        crate::_native::library()
            .map_err(::baml_bridge::Error::Sdk)?
            .call(#number, __timeout, #args)
            .await
    };
    Bodies {
        sync,
        async_,
        sync_with,
        async_with,
    }
}

// ───────────── crate files ─────────────

/// `src/_native.rs`: the program tables and the library slot.
pub(crate) fn render_native_module(analysis: &Analysis, lib_name: &str) -> String {
    let tables = &analysis.native;
    let functions = tables.functions.borrow();
    let function_entries = functions.iter().map(|(name, shape)| {
        quote! { ::baml_bridge::FunctionDecl { name: #name, shape: #shape } }
    });
    let types = tables.types.iter().map(String::as_str);
    let env = format!("{}_LIBRARY", lib_name.to_ascii_uppercase());
    crate::render_rust_file(
        crate::RUST_BANNER,
        quote! {
            //! The tables the runtime links to the loaded library's ids, and
            //! the library this SDK calls, loaded on first use.

            static PROGRAM: ::baml_bridge::Program = ::baml_bridge::Program {
                functions: &[#(#function_entries),*],
                types: &[#(#types),*],
            };

            static LIBRARY: ::baml_bridge::LibrarySlot =
                ::baml_bridge::LibrarySlot::new(&PROGRAM, #lib_name, #env);

            #[inline]
            pub(crate) fn library() -> ::std::result::Result<&'static ::baml_bridge::Library, ::baml_bridge::SdkError> {
                LIBRARY.get()
            }

            /// Load the BAML library now, to surface a missing or mismatched
            /// library at a predictable point.
            ///
            /// Optional: every generated function loads it on first call.
            /// The library is looked for in the path set by the environment
            /// variable this SDK names (see [`library_path`]), else next to the
            /// executable.
            pub fn init() -> ::std::result::Result<(), ::baml_bridge::Error> {
                LIBRARY.get().map(|_| ()).map_err(::baml_bridge::Error::Sdk)
            }

            /// Load the BAML library from `path` (a file built by
            /// `baml pack --native --shared` from the same sources as this SDK).
            pub fn init_with_path(path: impl ::std::convert::AsRef<::std::path::Path>) -> ::std::result::Result<(), ::baml_bridge::Error> {
                LIBRARY.init_with_path(path.as_ref()).map_err(::baml_bridge::Error::Sdk)
            }

            /// Where the BAML library is looked for when none is loaded yet.
            pub fn library_path() -> ::std::path::PathBuf {
                LIBRARY.path()
            }

            /// The loaded library, for counters and diagnostics.
            pub fn library_handle() -> ::std::result::Result<&'static ::baml_bridge::Library, ::baml_bridge::Error> {
                LIBRARY.get().map_err(::baml_bridge::Error::Sdk)
            }
        },
    )
}

/// The root items the native back end declares in place of the bridge's
/// invocation facade: `BamlOptions` with the per-call timeout.
pub(crate) fn root_items() -> TokenStream {
    quote! {
        mod _native;
        pub use _native::{init, init_with_path, library_handle, library_path};
        /// The runtime this SDK calls into (`baml_native`, under the name
        /// `baml_bridge` so code written for the bridge back end compiles).
        #[doc(inline)]
        pub use ::baml_bridge;

        /// Per-call options. On the native back end only the timeout exists;
        /// the library refuses a non-zero timeout until it supports deadlines.
        #[derive(Debug, Clone, Default)]
        pub struct BamlOptions {
            timeout_ms: ::std::option::Option<u32>,
        }
        impl BamlOptions {
            pub fn new() -> Self { Self::default() }
            pub fn timeout_ms(mut self, timeout: u32) -> Self { self.timeout_ms = ::std::option::Option::Some(timeout); self }
            #[doc(hidden)]
            pub fn timeout_ms_value(&self) -> u64 { self.timeout_ms.map_or(0, u64::from) }
        }
        impl ::std::convert::From<&BamlOptions> for BamlOptions {
            fn from(value: &BamlOptions) -> Self { value.clone() }
        }
    }
}

/// Every native skip reason a function signature can have, or `None` when
/// the function can be generated.
pub(crate) fn function_skip(
    fqn: &str,
    function: &baml_sdkgen_types::Function,
    local: bool,
    is_method: bool,
    receiver_generic: bool,
    analysis: &Analysis,
) -> Option<String> {
    if !local {
        return Some(
            "native back end: the library exports only the program's own functions".to_string(),
        );
    }
    if receiver_generic {
        return Some("native back end: generic classes are not supported yet".to_string());
    }
    if is_method {
        return Some("native back end: the library does not export class methods yet".to_string());
    }
    if fqn.contains('@') {
        return Some(
            "native back end: streaming and spec companions do not compile natively yet"
                .to_string(),
        );
    }
    if function.arguments.iter().any(|a| a.injected) {
        return Some("native back end: LLM functions do not compile natively yet".to_string());
    }
    if !function.generic_params.is_empty() {
        return Some("native back end: generic functions are not supported yet".to_string());
    }
    for arg in &function.arguments {
        if let Err(u) = check(&arg.ty, analysis) {
            return Some(format!("argument `{}`: {}", arg.name, u.reason));
        }
    }
    if let Err(u) = check(&function.return_type, analysis) {
        return Some(format!("return: {}", u.reason));
    }
    None
}

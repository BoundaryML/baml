//! Bridge3 Rust SDK code generation (Format v7 flat handles-only protocol):
//! `FooRef`, `FooArg<'a>`, `UnionRef`, `UnionArg<'a>`, ref-mode projections
//! (`Ref(T)`), and mixed-mode argument builders for `backend = "native"`.

use baml_sdkgen_types::{Class, ClassCrossing, ClassProperty, Enum, Name, Ty, TypeAlias};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::{
    analyze::Analysis,
    idents,
    native::{self, library_name, native_opaque},
    translate_ty::{self, TyCtx, Unsupported},
    unions::{self, UnionArmKind, UnionEnum},
};

/// Returns `true` when `name` is a concrete non-generic `ClassCrossing::Fields`
/// class that receives a companion `<Name>Ref` + `<Name>Arg<'a>`.
pub(crate) fn has_class_ref(name: &Name, analysis: &Analysis) -> bool {
    if native::is_host_callable(name)
        || analysis.crossing(name) == Some(ClassCrossing::HostValue)
        || native_opaque(name, analysis)
    {
        return false;
    }
    matches!(analysis.crossing(name), Some(ClassCrossing::Fields))
        && analysis.native.class_params(name).is_empty()
        && analysis.is_emitted(name)
}

fn avoid_leaf_type_collision(
    leaf: &[String],
    mut candidate: String,
    analysis: &Analysis,
) -> String {
    let taken = analysis.type_names_in(leaf);
    while taken.contains(&candidate) {
        candidate.push('_');
    }
    candidate
}

pub(crate) fn class_ref_name(name: &Name, analysis: &Analysis) -> String {
    let base = analysis.names.type_name(name);
    avoid_leaf_type_collision(
        analysis.names.module_path(name),
        format!("{base}Ref"),
        analysis,
    )
}

pub(crate) fn class_arg_name(name: &Name, analysis: &Analysis) -> String {
    let base = analysis.names.type_name(name);
    avoid_leaf_type_collision(
        analysis.names.module_path(name),
        format!("{base}Arg"),
        analysis,
    )
}

pub(crate) fn union_ref_name(
    leaf: &[String],
    union_enum: &UnionEnum,
    analysis: &Analysis,
) -> String {
    avoid_leaf_type_collision(leaf, format!("{}Ref", union_enum.rust_name), analysis)
}

pub(crate) fn union_arg_name(
    leaf: &[String],
    union_enum: &UnionEnum,
    analysis: &Analysis,
) -> String {
    avoid_leaf_type_collision(leaf, format!("{}Arg", union_enum.rust_name), analysis)
}

/// Returns the Rust path to `<Class>Ref` for a concrete `Fields` class `name`.
pub(crate) fn class_ref_path(name: &Name, analysis: &Analysis) -> TokenStream {
    let ref_ident = idents::ident(&class_ref_name(name, analysis));
    let mut path = module_prefix(name, analysis);
    path.extend(quote! { #ref_ident });
    path
}

/// Returns the Rust path to `<Class>Arg` for a concrete `Fields` class `name`.
pub(crate) fn class_arg_path(name: &Name, analysis: &Analysis) -> TokenStream {
    let arg_ident = idents::ident(&class_arg_name(name, analysis));
    let mut path = module_prefix(name, analysis);
    path.extend(quote! { #arg_ident });
    path
}

/// Returns the Rust path to `<Union>Ref` for a concrete synthesized union.
pub(crate) fn union_ref_path(
    leaf: &[String],
    union_enum: &UnionEnum,
    analysis: &Analysis,
) -> TokenStream {
    let ref_ident = idents::ident(&union_ref_name(leaf, union_enum, analysis));
    if leaf.is_empty() {
        quote! { crate::#ref_ident }
    } else {
        let segs = leaf.iter().map(|s| idents::ident(s));
        quote! { crate::#(#segs)::*::#ref_ident }
    }
}

/// Returns the Rust path to `<Union>Arg` for a concrete synthesized union.
pub(crate) fn union_arg_path(
    leaf: &[String],
    union_enum: &UnionEnum,
    analysis: &Analysis,
) -> TokenStream {
    let arg_ident = idents::ident(&union_arg_name(leaf, union_enum, analysis));
    if leaf.is_empty() {
        quote! { crate::#arg_ident }
    } else {
        let segs = leaf.iter().map(|s| idents::ident(s));
        quote! { crate::#(#segs)::*::#arg_ident }
    }
}

fn module_prefix(name: &Name, analysis: &Analysis) -> TokenStream {
    let segments = analysis.names.module_path(name);
    if segments.is_empty() {
        quote! { crate:: }
    } else {
        let idents = segments.iter().map(|s| idents::ident(s));
        quote! { crate::#(#idents)::*:: }
    }
}

/// Resolves non-recursive user aliases (except `baml.json.json`).
fn resolve<'a>(ty: &'a Ty, analysis: &'a Analysis) -> &'a Ty {
    let mut cur = ty;
    let mut hops = 0;
    while let Ty::TypeAlias(name) = cur {
        if translate_ty::is_canonical_json(name) {
            break;
        }
        match analysis.alias_body(name) {
            Some(body) if hops < 64 => {
                cur = body;
                hops += 1;
            }
            _ => break,
        }
    }
    cur
}

/// Whether `ty` is a concrete multi-arm union with a generated `<Name>Ref` / `<Name>Arg`.
fn concrete_union_for<'a>(
    ty: &Ty,
    ctx: &'a TyCtx<'a>,
) -> Option<(&'a [String], &'a UnionEnum, bool)> {
    // If `ty` reaches the union through a `TypeAlias` (directly or under `T?`),
    // `translate_ty` emits the alias path in that alias's defining module, so
    // look up the union in the alias's module first to keep `<Union>Ref::snapshot`
    // aligned with the struct field's Rust type.
    let mut alias_leaf: Option<&'a [String]> = None;
    let mut probe = ty;
    let mut hops = 0;
    loop {
        match probe {
            Ty::TypeAlias(name) if !translate_ty::is_canonical_json(name) && hops < 64 => {
                alias_leaf = Some(ctx.analysis.names.module_path(name));
                match ctx.analysis.alias_body(name) {
                    Some(body) => {
                        probe = body;
                        hops += 1;
                    }
                    None => break,
                }
            }
            Ty::Union(items) if hops < 64 => {
                let (arms, _) = unions::strip_null(items);
                if arms.len() == 1
                    && let Ty::TypeAlias(name) = &arms[0]
                    && !translate_ty::is_canonical_json(name)
                {
                    alias_leaf = Some(ctx.analysis.names.module_path(name));
                    match ctx.analysis.alias_body(name) {
                        Some(body) => {
                            probe = body;
                            hops += 1;
                            continue;
                        }
                        None => break,
                    }
                }
                break;
            }
            _ => break,
        }
    }

    let Ty::Union(items) = resolve(ty, ctx.analysis) else {
        return None;
    };
    let (arms, has_null) = unions::strip_null(items);
    if arms.len() < 2 {
        return None;
    }
    let (union_leaf, union_enum) = if let Some(leaf) = alias_leaf
        && let Some(u) = ctx.unions.lookup(leaf, items)
    {
        (leaf, u)
    } else if let Some(u) = ctx.unions.lookup(ctx.leaf, items) {
        (ctx.leaf, u)
    } else {
        let mut matches = ctx
            .fallback_leaves
            .iter()
            .filter_map(|leaf| ctx.unions.lookup(leaf, items).map(|u| (leaf.as_slice(), u)));
        match (matches.next(), matches.next()) {
            (Some(only), None) => only,
            _ => return None,
        }
    };
    if !union_enum.generic_params.is_empty() {
        return None;
    }
    if arms.iter().any(|a| {
        matches!(resolve(a, ctx.analysis), Ty::TypeAlias(n) if translate_ty::is_canonical_json(n))
    }) {
        return None;
    }
    if union_enum
        .arms
        .iter()
        .any(|a| matches!(a.kind, UnionArmKind::Literal(_)))
    {
        return None;
    }
    Some((union_leaf, union_enum, has_null))
}

/// Projects BAML type `ty` to its Bridge3 Rust `Ref(T)` return/field-getter type.
pub(crate) fn ref_ty(ty: &Ty, ctx: &TyCtx<'_>) -> Result<TokenStream, Unsupported> {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Int => Ok(quote! { ::core::primitive::i64 }),
        Ty::Float => Ok(quote! { ::core::primitive::f64 }),
        Ty::Bool => Ok(quote! { ::core::primitive::bool }),
        Ty::Null | Ty::Never => Ok(quote! { () }),
        Ty::String => Ok(quote! { crate::baml_bridge::StringRef }),
        Ty::Uint8Array => Ok(quote! { crate::baml_bridge::BytesRef }),
        Ty::Bigint => Ok(quote! { crate::baml_bridge::BigIntRef }),
        Ty::Literal(lit, ..) => Ok(match lit {
            baml_base::Literal::String(_) => quote! { ::std::string::String },
            baml_base::Literal::Int(_) => quote! { ::core::primitive::i64 },
            baml_base::Literal::Float(_) => quote! { ::core::primitive::f64 },
            baml_base::Literal::Bool(_) => quote! { ::core::primitive::bool },
            baml_base::Literal::Bigint(_) => quote! { crate::baml_bridge::BigInt },
        }),
        Ty::Enum(name) | Ty::EnumVariant(name, _) => Ok(translate_ty::type_path(name, analysis)),
        Ty::Class(name, args) => {
            if native::is_host_callable(name) {
                Ok(quote! { crate::baml_bridge::HostCallable })
            } else if analysis.crossing(name) == Some(ClassCrossing::HostValue) {
                Ok(quote! { crate::baml_bridge::HostValue })
            } else if native_opaque(name, analysis) {
                Ok(translate_ty::type_path(name, analysis))
            } else if args.is_empty() && has_class_ref(name, analysis) {
                Ok(class_ref_path(name, analysis))
            } else if !args.is_empty() {
                Ok(quote! { crate::baml_bridge::Value })
            } else {
                translate_ty::translate(ty, ctx)
            }
        }
        Ty::List(inner) => {
            let elem = ref_ty(inner, ctx)?;
            Ok(quote! { crate::baml_bridge::ListRef<#elem> })
        }
        Ty::Map { key, value } => {
            let k = translate_ty::translate(key, ctx)?;
            let v = ref_ty(value, ctx)?;
            Ok(quote! { crate::baml_bridge::MapRef<#k, #v> })
        }
        Ty::Tuple(items) => {
            let elems: Vec<TokenStream> = items
                .iter()
                .map(|t| ref_ty(t, ctx))
                .collect::<Result<_, _>>()?;
            if elems.is_empty() {
                Ok(quote! { () })
            } else {
                Ok(quote! { crate::baml_bridge::TupleRef<(#(#elems,)*)> })
            }
        }
        Ty::Future(val, throws) => {
            let val_ref = ref_ty(val, ctx)?;
            let throws_ty = match throws.as_ref() {
                Ty::Never => quote! { ::core::convert::Infallible },
                t => {
                    if let Some(filtered) = unions::filter_throws_type(t, analysis) {
                        ref_ty(&filtered, ctx)
                            .or_else(|_| translate_ty::translate_throws(t, ctx))
                            .unwrap_or_else(|_| quote! { crate::baml_bridge::Value })
                    } else {
                        translate_ty::translate_throws(t, ctx)
                            .unwrap_or_else(|_| quote! { crate::baml_bridge::Value })
                    }
                }
            };
            Ok(quote! { crate::baml_bridge::FutureRef<#val_ref, #throws_ty> })
        }
        Ty::Function {
            params,
            ret,
            throws,
        } => {
            let mut arg_tys = Vec::with_capacity(params.len());
            for p in params {
                arg_tys.push(translate_ty::translate(&p.ty, ctx)?);
            }
            let args_tuple = if arg_tys.is_empty() {
                quote! { () }
            } else {
                quote! { (#(#arg_tys,)*) }
            };
            let ret_ref = ref_ty(ret, ctx)?;
            let throws_ty = match throws.as_ref() {
                Ty::Never => quote! { ::core::convert::Infallible },
                t => {
                    if let Some(filtered) = unions::filter_throws_type(t, analysis) {
                        ref_ty(&filtered, ctx)
                            .or_else(|_| translate_ty::translate_throws(t, ctx))
                            .unwrap_or_else(|_| quote! { crate::baml_bridge::Value })
                    } else {
                        translate_ty::translate_throws(t, ctx)
                            .unwrap_or_else(|_| quote! { crate::baml_bridge::Value })
                    }
                }
            };
            Ok(quote! { crate::baml_bridge::FnRef<#args_tuple, #ret_ref, #throws_ty> })
        }
        Ty::Union(items) => {
            let (arms, has_null) = unions::strip_null(items);
            if arms.is_empty() {
                return Ok(quote! { () });
            }
            if arms.len() == 1 {
                let inner = ref_ty(&arms[0], ctx)?;
                return Ok(if has_null {
                    quote! { ::std::option::Option<#inner> }
                } else {
                    inner
                });
            }
            if let Some((leaf, union_enum, nullable)) = concrete_union_for(ty, ctx) {
                let path = union_ref_path(leaf, union_enum, analysis);
                return Ok(if nullable {
                    quote! { ::std::option::Option<#path> }
                } else {
                    path
                });
            }
            translate_ty::translate(ty, ctx)
        }
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => {
            Ok(quote! { crate::baml_bridge::Json })
        }
        Ty::Unknown | Ty::AssociatedTypeProjection { .. } => {
            Ok(quote! { crate::baml_bridge::Value })
        }
        Ty::TypeVar(v) => {
            let ident = idents::ident(v.as_str());
            Ok(quote! { #ident })
        }
        _ => translate_ty::translate(ty, ctx),
    }
}

/// Whether `<Ref(ty) as SnapshotType>::Value` has the exact same Rust type as
/// `translate_ty::translate(ty, ctx)` (modulo field-level `Box` wrapping).
fn ref_snapshot_matches_value(ty: &Ty, ctx: &TyCtx<'_>) -> bool {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Int
        | Ty::Float
        | Ty::Bool
        | Ty::Null
        | Ty::Never
        | Ty::String
        | Ty::Uint8Array
        | Ty::Bigint
        | Ty::Literal(..)
        | Ty::Enum(_)
        | Ty::EnumVariant(..)
        | Ty::Unknown => true,
        Ty::TypeAlias(name)
            if translate_ty::is_canonical_json(name) || analysis.is_recursive_alias(name) =>
        {
            true
        }
        Ty::Class(name, args) => {
            args.is_empty()
                && (has_class_ref(name, analysis)
                    || native_opaque(name, analysis)
                    || analysis.crossing(name) == Some(ClassCrossing::HostValue))
        }
        Ty::List(inner) => ref_snapshot_matches_value(inner, ctx),
        Ty::Map { value, .. } => ref_snapshot_matches_value(value, ctx),
        Ty::Tuple(items) => {
            items.len() <= 12 && items.iter().all(|t| ref_snapshot_matches_value(t, ctx))
        }
        Ty::Union(items) => {
            let (arms, _) = unions::strip_null(items);
            if arms.is_empty() {
                true
            } else if arms.len() == 1 {
                ref_snapshot_matches_value(&arms[0], ctx)
            } else {
                concrete_union_for(ty, ctx).is_some()
            }
        }
        _ => false,
    }
}

/// Returns the `Arg` type used inside `Into<...>` / `IntoListArg` / `IntoMapArg`
/// / `MaybeArg<...>` for a non-optional BAML type, parameterized with an explicit
/// lifetime.
fn elem_arg_ty_lt(ty: &Ty, lt: &TokenStream, ctx: &TyCtx<'_>) -> Option<TokenStream> {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Int => Some(quote! { crate::baml_bridge::ScalarArg<::core::primitive::i64> }),
        Ty::Float => Some(quote! { crate::baml_bridge::ScalarArg<::core::primitive::f64> }),
        Ty::Bool => Some(quote! { crate::baml_bridge::ScalarArg<::core::primitive::bool> }),
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            let p = translate_ty::type_path(name, analysis);
            Some(quote! { crate::baml_bridge::ScalarArg<#p> })
        }
        Ty::String => Some(quote! { crate::baml_bridge::StringArg<#lt> }),
        Ty::Uint8Array => Some(quote! { crate::baml_bridge::BytesArg<#lt> }),
        Ty::Bigint => Some(quote! { crate::baml_bridge::BigIntArg<#lt> }),
        Ty::Class(name, args) if args.is_empty() && has_class_ref(name, analysis) => {
            let p = class_arg_path(name, analysis);
            Some(quote! { #p<#lt> })
        }
        Ty::Union(_) => {
            let (leaf, union_enum, has_null) = concrete_union_for(ty, ctx)?;
            if has_null {
                return None;
            }
            let p = union_arg_path(leaf, union_enum, analysis);
            Some(quote! { #p<#lt> })
        }
        _ => None,
    }
}

/// Describes how one parameter of a Bridge3 function, method, setter, or
/// `FooRef::new` constructor is declared and encoded as a flat Format v7 slot.
pub(crate) struct MixedParam {
    /// Parameter declaration: `name: impl ...`.
    pub(crate) decl: TokenStream,
    /// Whether `decl` references the named lifetime `'__baml_a`.
    pub(crate) needs_lt: bool,
    /// Optional conversion statement run before the wire closure.
    pub(crate) convert: TokenStream,
    /// Statement encoding this parameter as a single flat Format v7 slot (`__w`).
    pub(crate) encode_slot: TokenStream,
}

/// Builds a [`MixedParam`] for a parameter `param` of BAML type `ty`.
pub(crate) fn mixed_param(
    param: &proc_macro2::Ident,
    ty: &Ty,
    ctx: &TyCtx<'_>,
) -> Result<MixedParam, Unsupported> {
    let analysis = ctx.analysis;
    let lt = quote! { '__baml_a };
    match resolve(ty, analysis) {
        Ty::String => Ok(MixedParam {
            decl: quote! { #param: impl ::std::convert::Into<crate::baml_bridge::StringArg<#lt>> },
            needs_lt: true,
            convert: quote! { let #param: crate::baml_bridge::StringArg<#lt> = ::std::convert::Into::into(#param); },
            encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
        }),
        Ty::Uint8Array => Ok(MixedParam {
            decl: quote! { #param: impl ::std::convert::Into<crate::baml_bridge::BytesArg<#lt>> },
            needs_lt: true,
            convert: quote! { let #param: crate::baml_bridge::BytesArg<#lt> = ::std::convert::Into::into(#param); },
            encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
        }),
        Ty::Bigint => Ok(MixedParam {
            decl: quote! { #param: impl ::std::convert::Into<crate::baml_bridge::BigIntArg<#lt>> },
            needs_lt: true,
            convert: quote! { let #param: crate::baml_bridge::BigIntArg<#lt> = ::std::convert::Into::into(#param); },
            encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
        }),
        Ty::Class(name, args) if args.is_empty() && has_class_ref(name, analysis) => {
            let arg_path = class_arg_path(name, analysis);
            Ok(MixedParam {
                decl: quote! { #param: impl ::std::convert::Into<#arg_path<#lt>> },
                needs_lt: true,
                convert: quote! { let #param: #arg_path<#lt> = ::std::convert::Into::into(#param); },
                encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
            })
        }
        Ty::List(inner) => {
            if let (Some(elem_arg), Ok(elem_ref)) =
                (elem_arg_ty_lt(inner, &lt, ctx), ref_ty(inner, ctx))
            {
                let tj = native::type_json(ty, analysis);
                return Ok(MixedParam {
                    decl: quote! { #param: impl crate::baml_bridge::IntoListArg<#lt, #elem_arg, #elem_ref> },
                    needs_lt: true,
                    convert: TokenStream::new(),
                    encode_slot: quote! {
                        let __tj = (#tj).to_string();
                        crate::baml_bridge::IntoListArg::encode_list_slot(&#param, &__tj, __w);
                    },
                });
            }
            let elem_ref = ref_ty(inner, ctx)?;
            Ok(MixedParam {
                decl: quote! { #param: &crate::baml_bridge::ListRef<#elem_ref> },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#param, __w); },
            })
        }
        Ty::Map { key, value } => {
            let k_ty = translate_ty::translate(key, ctx)?;
            if let (Some(val_arg), Ok(val_ref)) =
                (elem_arg_ty_lt(value, &lt, ctx), ref_ty(value, ctx))
            {
                let tj = native::type_json(ty, analysis);
                return Ok(MixedParam {
                    decl: quote! { #param: impl crate::baml_bridge::IntoMapArg<#lt, #k_ty, #val_arg, #val_ref> },
                    needs_lt: true,
                    convert: TokenStream::new(),
                    encode_slot: quote! {
                        let __tj = (#tj).to_string();
                        crate::baml_bridge::IntoMapArg::encode_map_slot(&#param, &__tj, __w);
                    },
                });
            }
            let val_ref = ref_ty(value, ctx)?;
            Ok(MixedParam {
                decl: quote! { #param: &crate::baml_bridge::MapRef<#k_ty, #val_ref> },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#param, __w); },
            })
        }
        Ty::Union(items) => {
            let (arms, has_null) = unions::strip_null(items);
            if has_null && arms.len() == 1 {
                if let Some((inner_arg, uses_lt)) = maybe_inner_arg(&arms[0], &lt, ctx) {
                    return Ok(MixedParam {
                        decl: quote! { #param: impl ::std::convert::Into<crate::baml_bridge::MaybeArg<#inner_arg>> },
                        needs_lt: uses_lt,
                        convert: quote! { let #param: crate::baml_bridge::MaybeArg<#inner_arg> = ::std::convert::Into::into(#param); },
                        encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                    });
                }
                let inner_ref = ref_ty(&arms[0], ctx)?;
                return Ok(MixedParam {
                    decl: quote! { #param: ::std::option::Option<&#inner_ref> },
                    needs_lt: false,
                    convert: TokenStream::new(),
                    encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                });
            }
            if let Some((leaf, union_enum, nullable)) = concrete_union_for(ty, ctx) {
                let arg_path = union_arg_path(leaf, union_enum, analysis);
                if nullable {
                    return Ok(MixedParam {
                        decl: quote! { #param: impl ::std::convert::Into<crate::baml_bridge::MaybeArg<#arg_path<#lt>>> },
                        needs_lt: true,
                        convert: quote! { let #param: crate::baml_bridge::MaybeArg<#arg_path<#lt>> = ::std::convert::Into::into(#param); },
                        encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                    });
                }
                return Ok(MixedParam {
                    decl: quote! { #param: impl ::std::convert::Into<#arg_path<#lt>> },
                    needs_lt: true,
                    convert: quote! { let #param: #arg_path<#lt> = ::std::convert::Into::into(#param); },
                    encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                });
            }
            let plain = translate_ty::translate(ty, ctx)?;
            let enc = native::encode_value(ty, &quote! { &#param }, ctx);
            Ok(MixedParam {
                decl: quote! { #param: #plain },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_slot: enc,
            })
        }
        Ty::Future(..) | Ty::Tuple(_) => {
            let rty = ref_ty(ty, ctx)?;
            Ok(MixedParam {
                decl: quote! { #param: &#rty },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#param, __w); },
            })
        }
        Ty::Int | Ty::Float | Ty::Bool | Ty::Null | Ty::Enum(_) | Ty::EnumVariant(..) => {
            let plain = translate_ty::translate(ty, ctx)?;
            Ok(MixedParam {
                decl: quote! { #param: #plain },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
            })
        }
        Ty::Class(name, _) if native_opaque(name, analysis) => {
            let plain = translate_ty::type_path(name, analysis);
            Ok(MixedParam {
                decl: quote! { #param: impl ::std::borrow::Borrow<#plain> },
                needs_lt: false,
                convert: quote! { let #param = ::std::borrow::Borrow::<#plain>::borrow(&#param); },
                encode_slot: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#param, __w); },
            })
        }
        _ => {
            let plain = translate_ty::translate(ty, ctx)?;
            let enc = native::encode_value(ty, &quote! { &#param }, ctx);
            Ok(MixedParam {
                decl: quote! { #param: #plain },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_slot: enc,
            })
        }
    }
}

/// Inner arg type for `MaybeArg<InnerArg>` on optional parameters `T?`.
fn maybe_inner_arg(ty: &Ty, lt: &TokenStream, ctx: &TyCtx<'_>) -> Option<(TokenStream, bool)> {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Int => Some((quote! { ::core::primitive::i64 }, false)),
        Ty::Float => Some((quote! { ::core::primitive::f64 }, false)),
        Ty::Bool => Some((quote! { ::core::primitive::bool }, false)),
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            Some((translate_ty::type_path(name, analysis), false))
        }
        Ty::String => Some((quote! { crate::baml_bridge::StringArg<#lt> }, true)),
        Ty::Uint8Array => Some((quote! { crate::baml_bridge::BytesArg<#lt> }, true)),
        Ty::Bigint => Some((quote! { crate::baml_bridge::BigIntArg<#lt> }, true)),
        Ty::Class(name, args) if args.is_empty() && has_class_ref(name, analysis) => {
            let p = class_arg_path(name, analysis);
            Some((quote! { #p<#lt> }, true))
        }
        Ty::Union(_) => {
            let (leaf, union_enum, has_null) = concrete_union_for(ty, ctx)?;
            if has_null {
                return None;
            }
            let p = union_arg_path(leaf, union_enum, analysis);
            Some((quote! { #p<#lt> }, true))
        }
        _ => None,
    }
}

/// Trial-decoding priority for flat Format v7 union arms so more-specific tags
/// match before widening tags (`int` before `float`/`bigint`, literals before
/// base scalars, concrete types before `unknown`/`Json`).
pub(crate) fn union_trial_priority(kind: &UnionArmKind, analysis: &Analysis) -> u8 {
    match kind {
        UnionArmKind::Literal(_) => 0,
        UnionArmKind::Payload(ty) => match resolve(ty, analysis) {
            Ty::Literal(..) | Ty::EnumVariant(..) => 0,
            Ty::Int => 1,
            Ty::Bool | Ty::Null | Ty::Enum(_) => 2,
            Ty::Float | Ty::Bigint => 3,
            Ty::String | Ty::Uint8Array => 4,
            Ty::Class(..) | Ty::List(_) | Ty::Map { .. } | Ty::Tuple(_) => 5,
            Ty::TypeAlias(n) if translate_ty::is_canonical_json(n) => 8,
            Ty::Unknown => 9,
            _ => 6,
        },
    }
}

/// Emits the complete Bridge3 companion types for a concrete non-generic
/// `ClassCrossing::Fields` class `name`: `FooRef`, `FooArg<'a>`, getters,
/// setters, constructors, pure-SDK `snapshot`, `downgrade`, methods, and all
/// flat Format v7 codec impls.
pub(crate) fn emit_class_ref(
    name: &Name,
    class: &Class,
    properties: &[ClassProperty],
    field_ctx: &TyCtx<'_>,
    ref_method_tokens: &[TokenStream],
) -> TokenStream {
    let analysis = field_ctx.analysis;
    if !has_class_ref(name, analysis) {
        return TokenStream::new();
    }
    let class_name = analysis.names.type_name(name);
    let class_ident = idents::ident(class_name);
    let ref_ident = idents::ident(&class_ref_name(name, analysis));
    let arg_ident = idents::ident(&class_arg_name(name, analysis));
    let qualified = library_name(name);
    let sdk_type_idx = analysis.native.type_index_of(name);
    let field_count = properties.len();

    let mut used_methods: std::collections::HashSet<String> = std::collections::HashSet::new();
    for m in class.static_methods.iter().chain(&class.instance_methods) {
        let cid = crate::names::CallableId::Method {
            class: name.clone(),
            method: m.name.clone(),
        };
        used_methods.insert(
            analysis
                .names
                .binding(&cid, crate::names::Binding::Direct)
                .to_string(),
        );
        used_methods.insert(
            analysis
                .names
                .binding(&cid, crate::names::Binding::DirectWithOptions)
                .to_string(),
        );
    }
    let ctor_ident = idents::ident(analysis.names.constructor(name));
    used_methods.insert(analysis.names.constructor(name).to_string());
    let mut alloc_unique = |base: &str| -> proc_macro2::Ident {
        let mut candidate = base.to_string();
        while used_methods.contains(&candidate) {
            candidate.push('_');
        }
        used_methods.insert(candidate.clone());
        idents::ident(&candidate)
    };
    let from_value_ident = alloc_unique("from_value");
    let snapshot_ident = alloc_unique("snapshot");
    let downgrade_ident = alloc_unique("downgrade");
    let repr_ident = alloc_unique("repr");

    let mut new_params = Vec::new();
    let mut new_needs_lt = false;
    let mut new_converts = Vec::new();
    let mut new_encodes = Vec::new();
    let mut getters_setters = Vec::new();
    let mut snapshot_fields = Vec::new();

    for (field_idx, prop) in properties.iter().enumerate() {
        let field_idx_u32 = u32::try_from(field_idx).unwrap_or(u32::MAX);
        let field_str = analysis.names.field(name, &prop.name);
        let field_ident = idents::ident(field_str);
        let param_ident = idents::ident(&format!(
            "__arg_{field_idx}_{}",
            field_str.trim_start_matches("r#")
        ));

        // Constructor parameter (all fields in declaration order)
        if let Ok(mp) = mixed_param(&param_ident, &prop.ty, field_ctx) {
            new_needs_lt |= mp.needs_lt;
            new_params.push(mp.decl);
            new_converts.push(mp.convert);
            new_encodes.push(mp.encode_slot);
        } else {
            let plain = translate_ty::translate(&prop.ty, field_ctx)
                .unwrap_or_else(|_| quote! { crate::baml_bridge::Value });
            let enc = native::encode_value(&prop.ty, &quote! { &#param_ident }, field_ctx);
            new_params.push(quote! { #param_ident: #plain });
            new_encodes.push(enc);
        }

        // Snapshot field decoder (reads one flat slot from `instance_fields`,
        // propagating `__visiting` for cycle detection across the object graph).
        let translated_str = translate_ty::translate(&prop.ty, field_ctx)
            .map(|t| t.to_string())
            .unwrap_or_default();
        let is_direct_box = translated_str.starts_with(":: std :: boxed :: Box <");
        let is_opt_box =
            translated_str.starts_with(":: std :: option :: Option < :: std :: boxed :: Box <");
        let snap_val_expr = if ref_snapshot_matches_value(&prop.ty, field_ctx)
            && let Ok(rty) = ref_ty(&prop.ty, field_ctx)
        {
            quote! {{
                let __ref_val = <#rty as crate::baml_bridge::DecodeRef>::decode_ref(&mut __r)
                    .map_err(crate::baml_bridge::Error::Decode)?;
                <#rty as crate::baml_bridge::SnapshotType>::snapshot_with(&__ref_val, __visiting)?
            }}
        } else {
            let dec = native::decode(&prop.ty, field_ctx);
            quote! {{
                let __r = &mut __r;
                let __dec = (|| -> ::std::result::Result<_, crate::baml_bridge::DecodeError> {
                    ::std::result::Result::Ok(#dec)
                })().map_err(crate::baml_bridge::Error::Decode)?;
                __dec
            }}
        };
        let boxed_snap = if is_direct_box {
            quote! { ::std::boxed::Box::new(#snap_val_expr) }
        } else if is_opt_box {
            quote! { (#snap_val_expr).map(::std::boxed::Box::new) }
        } else {
            snap_val_expr
        };
        snapshot_fields.push(quote! { #field_ident: #boxed_snap });

        // Getter: `pub fn <field>(&self) -> Result<Ref(field_ty), Error>`
        if let Ok(field_ref_ty) = ref_ty(&prop.ty, field_ctx) {
            let getter_ident = alloc_unique(field_str);
            let decode_expr = decode_ref_expr(&prop.ty, field_ctx);
            getters_setters.push(quote! {
                pub fn #getter_ident(&self) -> ::std::result::Result<#field_ref_ty, crate::baml_bridge::Error> {
                    let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                        crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                            ::std::format!("library does not list `{}`", #qualified)
                        ))
                    })?;
                    self.0.field_get_decoded(__type_id, #field_idx_u32, |mut __r| {
                        let __r = &mut __r;
                        #decode_expr
                    })
                }
            });
        }

        // Setter: `set_<field>(val)` without Option wrapper + `clear_<field>()` for optionals.
        let raw_stem = field_str.trim_start_matches("r#");
        let setter_ident = alloc_unique(&format!("set_{raw_stem}"));
        let clear_ident = alloc_unique(&format!("clear_{raw_stem}"));
        let resolved_prop = resolve(&prop.ty, analysis);
        let optional_inner = match resolved_prop {
            Ty::Union(items) => {
                let (arms, has_null) = unions::strip_null(items);
                if has_null && arms.len() == 1 {
                    Some(arms[0].clone())
                } else {
                    None
                }
            }
            _ => None,
        };
        let nullable_union = matches!(
            resolved_prop,
            Ty::Union(items) if unions::strip_null(items).1 && unions::strip_null(items).0.len() >= 2
        );
        let val_ident = format_ident!("value");

        if let Some(inner_ty) = optional_inner {
            if let Ok(mp) = mixed_param(&val_ident, &inner_ty, field_ctx) {
                let decl = mp.decl;
                let lt_decl = if mp.needs_lt {
                    quote! { <'__baml_a> }
                } else {
                    TokenStream::new()
                };
                let conv = mp.convert;
                let enc = mp.encode_slot;
                getters_setters.push(quote! {
                    pub fn #setter_ident #lt_decl (&self, #decl) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                        #conv
                        let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                            crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                                ::std::format!("library does not list `{}`", #qualified)
                            ))
                        })?;
                        self.0.field_set(__type_id, #field_idx_u32, |__w| {
                            #enc
                        })?;
                        ::std::result::Result::Ok(())
                    }

                    pub fn #clear_ident(&self) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                        let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                            crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                                ::std::format!("library does not list `{}`", #qualified)
                            ))
                        })?;
                        self.0.field_set(__type_id, #field_idx_u32, |__w| {
                            __w.slot_null();
                        })?;
                        ::std::result::Result::Ok(())
                    }
                });
            }
        } else if nullable_union {
            if let Some((leaf, union_enum, _)) = concrete_union_for(&prop.ty, field_ctx) {
                let uarg = union_arg_path(leaf, union_enum, analysis);
                getters_setters.push(quote! {
                    pub fn #setter_ident<'__baml_a>(
                        &self,
                        value: impl ::std::convert::Into<#uarg<'__baml_a>>,
                    ) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                        let value: #uarg<'__baml_a> = ::std::convert::Into::into(value);
                        let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                            crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                                ::std::format!("library does not list `{}`", #qualified)
                            ))
                        })?;
                        self.0.field_set(__type_id, #field_idx_u32, |__w| {
                            crate::baml_bridge::EncodeMixed::encode_mixed(&value, __w);
                        })?;
                        ::std::result::Result::Ok(())
                    }

                    pub fn #clear_ident(&self) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                        let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                            crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                                ::std::format!("library does not list `{}`", #qualified)
                            ))
                        })?;
                        self.0.field_set(__type_id, #field_idx_u32, |__w| {
                            __w.slot_null();
                        })?;
                        ::std::result::Result::Ok(())
                    }
                });
            } else if let Ty::Union(items) = resolved_prop {
                let (arms, _) = unions::strip_null(items);
                let non_null_ty = Ty::Union(arms.into());
                if let Ok(mp) = mixed_param(&val_ident, &non_null_ty, field_ctx) {
                    let decl = mp.decl;
                    let lt_decl = if mp.needs_lt {
                        quote! { <'__baml_a> }
                    } else {
                        TokenStream::new()
                    };
                    let conv = mp.convert;
                    let enc = mp.encode_slot;
                    getters_setters.push(quote! {
                        pub fn #setter_ident #lt_decl (&self, #decl) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                            #conv
                            let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                                crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                                    ::std::format!("library does not list `{}`", #qualified)
                                ))
                            })?;
                            self.0.field_set(__type_id, #field_idx_u32, |__w| {
                                #enc
                            })?;
                            ::std::result::Result::Ok(())
                        }

                        pub fn #clear_ident(&self) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                            let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                                crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                                    ::std::format!("library does not list `{}`", #qualified)
                                ))
                            })?;
                            self.0.field_set(__type_id, #field_idx_u32, |__w| {
                                __w.slot_null();
                            })?;
                            ::std::result::Result::Ok(())
                        }
                    });
                }
            }
        } else if let Ok(mp) = mixed_param(&val_ident, &prop.ty, field_ctx) {
            let decl = mp.decl;
            let lt_decl = if mp.needs_lt {
                quote! { <'__baml_a> }
            } else {
                TokenStream::new()
            };
            let conv = mp.convert;
            let enc = mp.encode_slot;
            getters_setters.push(quote! {
                pub fn #setter_ident #lt_decl (&self, #decl) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                    #conv
                    let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                        crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                            ::std::format!("library does not list `{}`", #qualified)
                        ))
                    })?;
                    self.0.field_set(__type_id, #field_idx_u32, |__w| {
                        #enc
                    })?;
                    ::std::result::Result::Ok(())
                }
            });
        }
    }

    let new_too_many = if new_params.len() > 7 {
        quote! { #[allow(clippy::too_many_arguments)] }
    } else {
        TokenStream::new()
    };
    let new_lt_decl = if new_needs_lt {
        quote! { <'__baml_a> }
    } else {
        TokenStream::new()
    };

    let ref_doc = format!("Live handle to a BAML `{class_name}` instance on `bex2_heap`.");
    let new_doc = format!("Allocates a new live `{class_name}` instance on `bex2_heap`.");
    let from_val_doc =
        format!("Allocates a live `{class_name}` on `bex2_heap` from a native value snapshot.");
    let snap_doc = format!(
        "Captures an eager Rust value snapshot of this live `{class_name}`. Returns an error with `err.is_cycle_error() == true` if the object graph contains a cycle."
    );
    let downgrade_doc = format!("Creates a non-rooting weak handle to this `{class_name}`.");
    let arg_doc = format!(
        "Flexible argument accepting `{class_name}`, `&{class_name}`, `{class_name}Ref`, or `&{class_name}Ref`."
    );

    quote! {
        #[doc = #ref_doc]
        #[derive(Clone, PartialEq, Eq, Hash)]
        pub struct #ref_ident(crate::baml_bridge::ObjectHandle);

        impl #ref_ident {
            #[doc = #new_doc]
            #new_too_many
            pub fn #ctor_ident #new_lt_decl (#(#new_params),*) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                #(#new_converts)*
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                let __linked = __lib.linked();
                let __type_id = __linked.type_id(#sdk_type_idx).ok_or_else(|| {
                    crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                        ::std::format!("library does not list `{}`", #qualified)
                    ))
                })?;
                let __handle = crate::baml_bridge::ObjectHandle::alloc(__linked, __type_id, |__w| {
                    __w.count(#field_count);
                    #(#new_encodes)*
                })?;
                ::std::result::Result::Ok(Self(__handle))
            }

            #[doc = #from_val_doc]
            pub fn #from_value_ident(value: &#class_ident) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                let __linked = __lib.linked();
                let __type_id = __linked.type_id(#sdk_type_idx).ok_or_else(|| {
                    crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                        ::std::format!("library does not list `{}`", #qualified)
                    ))
                })?;
                let __handle = crate::baml_bridge::ObjectHandle::alloc(__linked, __type_id, |__w| {
                    value.__baml_encode_field_slots(__w);
                })?;
                ::std::result::Result::Ok(Self(__handle))
            }

            #[doc = #snap_doc]
            pub fn #snapshot_ident(&self) -> ::std::result::Result<#class_ident, crate::baml_bridge::Error> {
                let mut __visiting = ::std::collections::HashSet::new();
                <Self as crate::baml_bridge::SnapshotType>::snapshot_with(self, &mut __visiting)
            }

            #[doc = #downgrade_doc]
            pub fn #downgrade_ident(&self) -> ::std::result::Result<crate::baml_bridge::WeakRef<Self>, crate::baml_bridge::HandleError> {
                <Self as crate::baml_bridge::RefObject>::downgrade(self)
            }

            /// Cycle-safe string representation from `baml_lib_repr`.
            pub fn #repr_ident(&self) -> ::std::result::Result<::std::string::String, crate::baml_bridge::HandleError> {
                self.0.repr()
            }

            #(#getters_setters)*

            #(#ref_method_tokens)*
        }

        impl ::std::fmt::Debug for #ref_ident {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Debug::fmt(&self.0, f)
            }
        }

        impl crate::baml_bridge::RefObject for #ref_ident {
            fn object_handle(&self) -> &crate::baml_bridge::ObjectHandle {
                &self.0
            }
            fn from_object_handle(
                handle: crate::baml_bridge::ObjectHandle,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                ::std::result::Result::Ok(Self(handle))
            }
            fn expected_handle_kind() -> ::core::primitive::u8 {
                crate::baml_bridge::handle_kind::INSTANCE
            }
            fn expected_type_name() -> ::std::option::Option<&'static ::core::primitive::str> {
                ::std::option::Option::Some(#qualified)
            }
        }

        impl crate::baml_bridge::SnapshotType for #ref_ident {
            type Value = #class_ident;
            #[allow(unused_variables, unused_mut)]
            fn snapshot_with(
                &self,
                __visiting: &mut ::std::collections::HashSet<::core::primitive::u64>,
            ) -> ::std::result::Result<#class_ident, crate::baml_bridge::Error> {
                let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                    crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                        ::std::format!("library does not list `{}`", #qualified)
                    ))
                })?;
                self.0.snapshot_instance_with(__type_id, __visiting, |mut __r, __visiting| {
                    ::std::result::Result::Ok(#class_ident {
                        #(#snapshot_fields,)*
                    })
                })
            }
        }

        impl crate::baml_bridge::DecodeRef for #ref_ident {
            fn decode_ref(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let handle = crate::baml_bridge::handles::read_ref_instance_dynamic(
                    r,
                    #sdk_type_idx,
                    #qualified,
                )?;
                ::std::result::Result::Ok(Self(handle))
            }
        }

        impl crate::baml_bridge::EncodeMixed for #ref_ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.slot_handle(self.0.handle());
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#ref_ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.slot_handle(self.0.handle());
            }
        }

        impl crate::baml_bridge::codec::EncodeDynamic for #ref_ident {
            fn encode_dynamic(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.slot_handle(self.0.handle());
            }
        }

        impl crate::baml_bridge::codec::FromDynamic for #ref_ident {
            fn from_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let pos = r.position();
                if r.u8()? == crate::baml_bridge::tag::REF_HANDLE {
                    let id_pos = r.position();
                    let id = r.u64()?;
                    let kind = r.u8()?;
                    let type_id = r.u32()?;
                    if kind == crate::baml_bridge::handle_kind::INSTANCE
                        && r.is_type(type_id, #sdk_type_idx)?
                    {
                        let handle = r.adopt_handle(id_pos, id)?;
                        return ::std::result::Result::Ok(::std::option::Option::Some(Self(
                            crate::baml_bridge::ObjectHandle::from_parts(handle, r.linked_arc()),
                        )));
                    }
                }
                r.seek(pos);
                ::std::result::Result::Ok(::std::option::Option::None)
            }
        }

        impl crate::baml_bridge::EncodeMixed for #class_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                <Self as crate::baml_bridge::codec::Encode>::encode(self, __w);
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#class_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                <#class_ident as crate::baml_bridge::codec::Encode>::encode(*self, __w);
            }
        }

        #[doc = #arg_doc]
        pub enum #arg_ident<'a> {
            Value(&'a #class_ident),
            Owned(#class_ident),
            Ref(&'a #ref_ident),
            OwnedRef(#ref_ident),
        }

        impl<'a> ::std::convert::From<&'a #class_ident> for #arg_ident<'a> {
            fn from(v: &'a #class_ident) -> Self { Self::Value(v) }
        }
        impl<'a> ::std::convert::From<&'a &'a #class_ident> for #arg_ident<'a> {
            fn from(v: &'a &'a #class_ident) -> Self { Self::Value(*v) }
        }
        impl ::std::convert::From<#class_ident> for #arg_ident<'_> {
            fn from(v: #class_ident) -> Self { Self::Owned(v) }
        }
        impl<'a> ::std::convert::From<&'a #ref_ident> for #arg_ident<'a> {
            fn from(v: &'a #ref_ident) -> Self { Self::Ref(v) }
        }
        impl<'a> ::std::convert::From<&'a &'a #ref_ident> for #arg_ident<'a> {
            fn from(v: &'a &'a #ref_ident) -> Self { Self::Ref(*v) }
        }
        impl ::std::convert::From<#ref_ident> for #arg_ident<'_> {
            fn from(v: #ref_ident) -> Self { Self::OwnedRef(v) }
        }
        impl<'a> ::std::convert::From<&'a #class_ident> for crate::baml_bridge::MaybeArg<#arg_ident<'a>> {
            fn from(v: &'a #class_ident) -> Self { Self(::std::option::Option::Some(#arg_ident::Value(v))) }
        }
        impl ::std::convert::From<#class_ident> for crate::baml_bridge::MaybeArg<#arg_ident<'_>> {
            fn from(v: #class_ident) -> Self { Self(::std::option::Option::Some(#arg_ident::Owned(v))) }
        }
        impl<'a> ::std::convert::From<&'a #ref_ident> for crate::baml_bridge::MaybeArg<#arg_ident<'a>> {
            fn from(v: &'a #ref_ident) -> Self { Self(::std::option::Option::Some(#arg_ident::Ref(v))) }
        }
        impl ::std::convert::From<#ref_ident> for crate::baml_bridge::MaybeArg<#arg_ident<'_>> {
            fn from(v: #ref_ident) -> Self { Self(::std::option::Option::Some(#arg_ident::OwnedRef(v))) }
        }

        impl crate::baml_bridge::EncodeMixed for #arg_ident<'_> {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                match self {
                    Self::Value(v) => crate::baml_bridge::EncodeMixed::encode_mixed(*v, __w),
                    Self::Owned(v) => crate::baml_bridge::EncodeMixed::encode_mixed(v, __w),
                    Self::Ref(r) => __w.slot_handle(r.0.handle()),
                    Self::OwnedRef(r) => __w.slot_handle(r.0.handle()),
                }
            }
        }
    }
}

/// Emits an expression decoding one flat Format v7 slot into `Ref(ty)` from `__r`.
pub(crate) fn decode_ref_expr(ty: &Ty, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Literal(lit, ..) => match lit {
            baml_base::Literal::String(s) => {
                let s = s.as_str();
                quote! {{
                    let __v = <::std::string::String as crate::baml_bridge::codec::Decode>::decode(__r)?;
                    if __v != #s {
                        return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                            expected: #s,
                            got: "another string",
                        });
                    }
                    ::std::result::Result::Ok(__v)
                }}
            }
            baml_base::Literal::Int(i) => {
                let label = i.to_string();
                quote! {{
                    let __v = <::core::primitive::i64 as crate::baml_bridge::codec::Decode>::decode(__r)?;
                    if __v != #i {
                        return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                            expected: #label,
                            got: "another int",
                        });
                    }
                    ::std::result::Result::Ok(__v)
                }}
            }
            baml_base::Literal::Bool(b) => {
                let label = if *b { "true" } else { "false" };
                quote! {{
                    let __v = <::core::primitive::bool as crate::baml_bridge::codec::Decode>::decode(__r)?;
                    if __v != #b {
                        return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                            expected: #label,
                            got: "another bool",
                        });
                    }
                    ::std::result::Result::Ok(__v)
                }}
            }
            baml_base::Literal::Float(f) => {
                let fv = f.parse::<f64>().unwrap_or(0.0);
                quote! {{
                    let __v = <::core::primitive::f64 as crate::baml_bridge::codec::Decode>::decode(__r)?;
                    if __v.to_bits() != (#fv).to_bits() {
                        return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                            expected: #f,
                            got: "another float",
                        });
                    }
                    ::std::result::Result::Ok(__v)
                }}
            }
            baml_base::Literal::Bigint(b) => {
                let s = b.to_string();
                let label = format!("{s}n");
                quote! {{
                    let __v = <crate::baml_bridge::BigInt as crate::baml_bridge::codec::Decode>::decode(__r)?;
                    if __v != <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#s).unwrap_or_default() {
                        return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                            expected: #label,
                            got: "another bigint",
                        });
                    }
                    ::std::result::Result::Ok(__v)
                }}
            }
        },
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => {
            quote! { crate::baml_bridge::decode_json(__r) }
        }
        _ => {
            if let Ok(rty) = ref_ty(ty, ctx) {
                quote! { <#rty as crate::baml_bridge::DecodeRef>::decode_ref(__r) }
            } else {
                quote! { crate::baml_bridge::codec::Decode::decode(__r) }
            }
        }
    }
}

/// Emits `<Union>Ref` and `<Union>Arg<'a>` for a concrete synthesized union.
pub(crate) fn emit_union_ref(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> TokenStream {
    if !union_enum.generic_params.is_empty() {
        return TokenStream::new();
    }
    let analysis = ctx.analysis;
    let val_ident = idents::ident(&union_enum.rust_name);
    let fallback_impls = || {
        quote! {
            impl crate::baml_bridge::SnapshotType for #val_ident {
                type Value = Self;
                fn snapshot_with(
                    &self,
                    _: &mut ::std::collections::HashSet<::core::primitive::u64>,
                ) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                    ::std::result::Result::Ok(::std::clone::Clone::clone(self))
                }
            }

            impl crate::baml_bridge::DecodeRef for #val_ident {
                fn decode_ref(
                    r: &mut crate::baml_bridge::Reader<'_>,
                ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                    <Self as crate::baml_bridge::codec::Decode>::decode(r)
                }
            }

            impl crate::baml_bridge::EncodeMixed for #val_ident {
                fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                    <Self as crate::baml_bridge::codec::Encode>::encode(self, w);
                }
            }

            impl crate::baml_bridge::EncodeMixed for &#val_ident {
                fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                    <#val_ident as crate::baml_bridge::codec::Encode>::encode(*self, w);
                }
            }
        }
    };
    if union_enum.arms.iter().any(|arm| match &arm.kind {
        UnionArmKind::Payload(ty) => {
            matches!(resolve(ty, analysis), Ty::TypeAlias(n) if translate_ty::is_canonical_json(n))
        }
        UnionArmKind::Literal(_) => false,
    }) {
        return fallback_impls();
    }
    let mut arm_ref_tys = Vec::with_capacity(union_enum.arms.len());
    let mut arm_val_tys = Vec::with_capacity(union_enum.arms.len());
    for arm in &union_enum.arms {
        match &arm.kind {
            UnionArmKind::Payload(ty) => {
                let Ok(rty) = ref_ty(ty, ctx) else {
                    return fallback_impls();
                };
                let Ok(vty) = translate_ty::translate(ty, ctx) else {
                    return fallback_impls();
                };
                arm_ref_tys.push((ty, rty));
                arm_val_tys.push((ty, vty));
            }
            UnionArmKind::Literal(_) => {
                return fallback_impls();
            }
        }
    }

    let ref_name_str = union_ref_name(ctx.leaf, union_enum, analysis);
    let ref_ident = idents::ident(&ref_name_str);
    let arg_ident = idents::ident(&union_arg_name(ctx.leaf, union_enum, analysis));

    // Order trial arms so narrower types (int) are tried before widening types (float/bigint).
    let mut trial_indices: Vec<usize> = union_enum.trial_order.clone();
    trial_indices.sort_by_key(|&idx| union_trial_priority(&union_enum.arms[idx].kind, analysis));

    let mut ref_variants = Vec::new();
    let mut arg_variants = Vec::new();
    let mut encode_ref_arms = Vec::new();
    let mut encode_arg_arms = Vec::new();
    let mut snapshot_arms = Vec::new();
    let mut from_impls = Vec::new();
    let mut seen_from_types = std::collections::HashSet::new();

    let decode_trials: Vec<TokenStream> = trial_indices
        .iter()
        .map(|&idx| {
            let arm = &union_enum.arms[idx];
            let variant = idents::ident(&arm.variant);
            let (_, rty) = &arm_ref_tys[idx];
            quote! {
                {
                    let __pos = __r.position();
                    if let ::std::result::Result::Ok(__v) = <#rty as crate::baml_bridge::DecodeRef>::decode_ref(__r) {
                        return ::std::result::Result::Ok(Self::#variant(__v));
                    }
                    __r.seek(__pos);
                }
            }
        })
        .collect();

    for ((arm, (arm_ty, rty)), (_, vty)) in
        union_enum.arms.iter().zip(&arm_ref_tys).zip(&arm_val_tys)
    {
        let variant = idents::ident(&arm.variant);

        ref_variants.push(quote! { #variant(#rty) });
        encode_ref_arms.push(quote! {
            Self::#variant(__v) => crate::baml_bridge::EncodeMixed::encode_mixed(__v, __w),
        });
        let snap_expr =
            quote! { <#rty as crate::baml_bridge::SnapshotType>::snapshot_with(__v, __visiting)? };
        snapshot_arms.push(quote! {
            Self::#variant(__v) => ::std::result::Result::Ok(#val_ident::#variant(#snap_expr)),
        });

        if let Some(arm_arg) = elem_arg_ty_lt(arm_ty, &quote! { 'a }, ctx) {
            arg_variants.push(quote! { #variant(#arm_arg) });
            encode_arg_arms.push(quote! {
                Self::#variant(__v) => crate::baml_bridge::EncodeMixed::encode_mixed(__v, __w),
            });
            let rty_key = rty.to_string();
            let vty_key = vty.to_string();
            if seen_from_types.insert(format!("ref:{rty_key}")) && rty_key != vty_key {
                from_impls.push(quote! {
                    impl<'a> ::std::convert::From<&'a #rty> for #arg_ident<'a> {
                        fn from(v: &'a #rty) -> Self { Self::#variant(::std::convert::Into::into(v)) }
                    }
                    impl ::std::convert::From<#rty> for #arg_ident<'_> {
                        fn from(v: #rty) -> Self { Self::#variant(::std::convert::Into::into(v)) }
                    }
                });
            }
            if seen_from_types.insert(format!("val:{vty_key}")) {
                from_impls.push(quote! {
                    impl<'a> ::std::convert::From<&'a #vty> for #arg_ident<'a> {
                        fn from(v: &'a #vty) -> Self { Self::#variant(::std::convert::Into::into(v)) }
                    }
                    impl ::std::convert::From<#vty> for #arg_ident<'_> {
                        fn from(v: #vty) -> Self { Self::#variant(::std::convert::Into::into(v)) }
                    }
                });
            }
            if matches!(resolve(arm_ty, analysis), Ty::String)
                && seen_from_types.insert("str".to_string())
            {
                from_impls.push(quote! {
                    impl<'a> ::std::convert::From<&'a ::core::primitive::str> for #arg_ident<'a> {
                        fn from(v: &'a ::core::primitive::str) -> Self {
                            Self::#variant(crate::baml_bridge::StringArg::Borrowed(v))
                        }
                    }
                });
            }
        }
    }

    let uarg_doc = format!(
        "Flexible union argument accepting `{}`, `{}Ref`, or any branch value/ref.",
        union_enum.rust_name, union_enum.rust_name
    );
    let can_eq_hash = arm_ref_tys.iter().all(|(ty, _)| ref_ty_is_eq_hash(ty, ctx));
    let ref_derives = if can_eq_hash {
        quote! { #[derive(Debug, Clone, PartialEq, Eq, Hash)] }
    } else {
        quote! { #[derive(Debug, Clone, PartialEq)] }
    };

    quote! {
        #ref_derives
        pub enum #ref_ident {
            #(#ref_variants,)*
        }

        impl #ref_ident {
            /// Captures an eager value snapshot of the currently held union branch.
            pub fn snapshot(&self) -> ::std::result::Result<#val_ident, crate::baml_bridge::Error> {
                let mut __visiting = ::std::collections::HashSet::new();
                <Self as crate::baml_bridge::SnapshotType>::snapshot_with(self, &mut __visiting)
            }
        }

        impl crate::baml_bridge::SnapshotType for #ref_ident {
            type Value = #val_ident;
            fn snapshot_with(
                &self,
                __visiting: &mut ::std::collections::HashSet<::core::primitive::u64>,
            ) -> ::std::result::Result<#val_ident, crate::baml_bridge::Error> {
                match self {
                    #(#snapshot_arms)*
                }
            }
        }

        impl crate::baml_bridge::DecodeRef for #ref_ident {
            fn decode_ref(
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                #(#decode_trials)*
                ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                    expected: #ref_name_str,
                    got: "another union arm",
                })
            }
        }

        impl crate::baml_bridge::EncodeMixed for #ref_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                match self {
                    #(#encode_ref_arms)*
                }
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#ref_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                crate::baml_bridge::EncodeMixed::encode_mixed(*self, __w);
            }
        }

        impl crate::baml_bridge::codec::EncodeDynamic for #ref_ident {
            fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                crate::baml_bridge::EncodeMixed::encode_mixed(self, __w);
            }
        }

        impl crate::baml_bridge::codec::FromDynamic for #ref_ident {
            fn from_dynamic(
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __pos = __r.position();
                match <Self as crate::baml_bridge::DecodeRef>::decode_ref(__r) {
                    ::std::result::Result::Ok(v) => ::std::result::Result::Ok(::std::option::Option::Some(v)),
                    ::std::result::Result::Err(_) => {
                        __r.seek(__pos);
                        ::std::result::Result::Ok(::std::option::Option::None)
                    }
                }
            }
        }

        impl crate::baml_bridge::SnapshotType for #val_ident {
            type Value = Self;
            fn snapshot_with(
                &self,
                _: &mut ::std::collections::HashSet<::core::primitive::u64>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                ::std::result::Result::Ok(::std::clone::Clone::clone(self))
            }
        }

        impl crate::baml_bridge::DecodeRef for #val_ident {
            fn decode_ref(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::Decode>::decode(r)
            }
        }

        impl crate::baml_bridge::EncodeMixed for #val_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                <Self as crate::baml_bridge::codec::Encode>::encode(self, __w);
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#val_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                <#val_ident as crate::baml_bridge::codec::Encode>::encode(*self, __w);
            }
        }

        /// Flexible union argument accepting `#val_ident`, `#ref_ident`, or any branch value/ref.
        #[doc = #uarg_doc]
        pub enum #arg_ident<'a> {
            __Value(&'a #val_ident),
            __Owned(#val_ident),
            __Ref(&'a #ref_ident),
            __OwnedRef(#ref_ident),
            #(#arg_variants,)*
        }

        impl<'a> ::std::convert::From<&'a #val_ident> for #arg_ident<'a> {
            fn from(v: &'a #val_ident) -> Self { Self::__Value(v) }
        }
        impl ::std::convert::From<#val_ident> for #arg_ident<'_> {
            fn from(v: #val_ident) -> Self { Self::__Owned(v) }
        }
        impl<'a> ::std::convert::From<&'a #ref_ident> for #arg_ident<'a> {
            fn from(v: &'a #ref_ident) -> Self { Self::__Ref(v) }
        }
        impl ::std::convert::From<#ref_ident> for #arg_ident<'_> {
            fn from(v: #ref_ident) -> Self { Self::__OwnedRef(v) }
        }
        impl<'a> ::std::convert::From<&'a #val_ident> for crate::baml_bridge::MaybeArg<#arg_ident<'a>> {
            fn from(v: &'a #val_ident) -> Self { Self(::std::option::Option::Some(#arg_ident::__Value(v))) }
        }
        impl ::std::convert::From<#val_ident> for crate::baml_bridge::MaybeArg<#arg_ident<'_>> {
            fn from(v: #val_ident) -> Self { Self(::std::option::Option::Some(#arg_ident::__Owned(v))) }
        }
        impl<'a> ::std::convert::From<&'a #ref_ident> for crate::baml_bridge::MaybeArg<#arg_ident<'a>> {
            fn from(v: &'a #ref_ident) -> Self { Self(::std::option::Option::Some(#arg_ident::__Ref(v))) }
        }
        impl ::std::convert::From<#ref_ident> for crate::baml_bridge::MaybeArg<#arg_ident<'_>> {
            fn from(v: #ref_ident) -> Self { Self(::std::option::Option::Some(#arg_ident::__OwnedRef(v))) }
        }
        #(#from_impls)*

        impl crate::baml_bridge::EncodeMixed for #arg_ident<'_> {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                match self {
                    Self::__Value(v) => crate::baml_bridge::EncodeMixed::encode_mixed(*v, __w),
                    Self::__Owned(v) => crate::baml_bridge::EncodeMixed::encode_mixed(v, __w),
                    Self::__Ref(r) => crate::baml_bridge::EncodeMixed::encode_mixed(*r, __w),
                    Self::__OwnedRef(r) => crate::baml_bridge::EncodeMixed::encode_mixed(r, __w),
                    #(#encode_arg_arms)*
                }
            }
        }
    }
}

fn ref_ty_is_eq_hash(ty: &Ty, ctx: &TyCtx<'_>) -> bool {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Float | Ty::Unknown | Ty::Literal(baml_base::Literal::Float(_), ..) => false,
        Ty::TypeAlias(n) if translate_ty::is_canonical_json(n) => false,
        Ty::Class(name, args) => {
            !(!args.is_empty()
                || native::is_host_callable(name)
                || analysis.crossing(name) == Some(ClassCrossing::HostValue))
        }
        Ty::Union(items) => {
            let (arms, _) = unions::strip_null(items);
            arms.iter().all(|a| ref_ty_is_eq_hash(a, ctx))
        }
        _ => true,
    }
}

/// Emits `DecodeRef`, `EncodeMixed`, `SnapshotType`, `DecodeMapKey`, and
/// `MapKeyInput` for a generated native enum.
pub(crate) fn emit_enum_ref_impls(name: &Name, enum_: &Enum, analysis: &Analysis) -> TokenStream {
    let ident = idents::ident(analysis.names.type_name(name));
    let _ = enum_;
    quote! {
        impl crate::baml_bridge::SnapshotType for #ident {
            type Value = Self;
            fn snapshot_with(
                &self,
                _: &mut ::std::collections::HashSet<::core::primitive::u64>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                ::std::result::Result::Ok(*self)
            }
        }

        impl crate::baml_bridge::DecodeRef for #ident {
            fn decode_ref(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::Decode>::decode(r)
            }
        }

        impl crate::baml_bridge::EncodeMixed for #ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                <Self as crate::baml_bridge::codec::Encode>::encode(self, w);
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                <#ident as crate::baml_bridge::codec::Encode>::encode(*self, w);
            }
        }

        impl crate::baml_bridge::DecodeMapKey for #ident {
            fn decode_map_key(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::Decode>::decode(r)
            }
        }

        impl crate::baml_bridge::MapKeyInput<#ident> for #ident {}
        impl crate::baml_bridge::MapKeyInput<#ident> for &#ident {}
    }
}

/// Emits `DecodeRef`, `EncodeMixed`, and `SnapshotType` for a generated opaque class.
pub(crate) fn emit_opaque_ref_impls(name: &Name, analysis: &Analysis) -> TokenStream {
    let ident = idents::ident(analysis.names.type_name(name));
    quote! {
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
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::Decode>::decode(r)
            }
        }

        impl crate::baml_bridge::EncodeMixed for #ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.slot_handle(&self.0);
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.slot_handle(&self.0);
            }
        }
    }
}

/// Emits companion `<Alias>Ref` / `<Alias>Arg<'a>` type aliases when a user
/// defines a non-recursive type alias to a concrete union or concrete `Fields` class.
pub(crate) fn emit_type_alias_ref(name: &Name, alias: &TypeAlias, ctx: &TyCtx<'_>) -> TokenStream {
    if ctx.analysis.backend != crate::Backend::Native || alias.recursive {
        return TokenStream::new();
    }
    let alias_name = ctx.analysis.names.type_name(name);
    let alias_leaf = ctx.analysis.names.module_path(name);
    let ref_alias_ident = idents::ident(&avoid_leaf_type_collision(
        alias_leaf,
        format!("{alias_name}Ref"),
        ctx.analysis,
    ));
    let arg_alias_ident = idents::ident(&avoid_leaf_type_collision(
        alias_leaf,
        format!("{alias_name}Arg"),
        ctx.analysis,
    ));
    if let Some((leaf, union_enum, has_null)) = concrete_union_for(&alias.resolves_to, ctx)
        && !has_null
    {
        let uref = union_ref_path(leaf, union_enum, ctx.analysis);
        let uarg = union_arg_path(leaf, union_enum, ctx.analysis);
        return quote! {
            pub type #ref_alias_ident = #uref;
            pub type #arg_alias_ident<'a> = #uarg<'a>;
        };
    }
    if let Ty::Class(target, args) = resolve(&alias.resolves_to, ctx.analysis)
        && args.is_empty()
        && has_class_ref(target, ctx.analysis)
    {
        let cref = class_ref_path(target, ctx.analysis);
        let carg = class_arg_path(target, ctx.analysis);
        return quote! {
            pub type #ref_alias_ident = #cref;
            pub type #arg_alias_ident<'a> = #carg<'a>;
        };
    }
    TokenStream::new()
}

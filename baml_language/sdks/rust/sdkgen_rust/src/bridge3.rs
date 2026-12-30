//! Bridge3 Rust SDK code generation: `FooRef`, `FooArg<'a>`, `UnionRef`,
//! `UnionArg<'a>`, ref-mode projections (`Ref(T)`), and mixed-mode argument
//! builders for `backend = "native"`.

use baml_sdkgen_types::{
    Class, ClassCrossing, ClassProperty, Enum, Interface, Name, Ty, TypeAlias,
};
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

/// Returns `true` when `name` is a generic `ClassCrossing::Fields` class that
/// receives a codec-carrying Bridge3 `<Name>Ref<T, ...>` handle struct.
pub(crate) fn has_generic_class_ref(name: &Name, analysis: &Analysis) -> bool {
    if native::is_host_callable(name)
        || analysis.crossing(name) == Some(ClassCrossing::HostValue)
        || native_opaque(name, analysis)
    {
        return false;
    }
    matches!(analysis.crossing(name), Some(ClassCrossing::Fields))
        && !analysis.native.class_params(name).is_empty()
        && analysis.is_emitted(name)
}

/// Returns the leaf module segments for a non-generic interface ref `name`.
pub(crate) fn interface_ref_leaf(name: &Name) -> Vec<String> {
    baml_sdkgen_types::namespace_segments(name)
}

/// Returns the Rust path to `<Interface>Ref` for a non-generic interface `name`.
pub(crate) fn interface_ref_path(name: &Name, analysis: &Analysis) -> TokenStream {
    let leaf = interface_ref_leaf(name);
    let ref_name = avoid_leaf_type_collision(&leaf, format!("{}Ref", name.name()), analysis);
    let ref_ident = idents::ident(&ref_name);
    if leaf.is_empty() {
        quote! { crate::#ref_ident }
    } else {
        let segs = leaf.iter().map(|s| idents::ident(s));
        quote! { crate::#(#segs)::*::#ref_ident }
    }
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
    let Ty::Union(items) = resolve(ty, ctx.analysis) else {
        return None;
    };
    let (arms, has_null) = unions::strip_null(items);
    if arms.len() < 2 {
        return None;
    }
    let (union_leaf, union_enum) = if let Some(u) = ctx.unions.lookup(ctx.leaf, items) {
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
    // Check all arms can project to ref types (skip unions with unsupported arms like json or literal-only).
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
            } else if !args.is_empty() && has_generic_class_ref(name, analysis) {
                let p = class_ref_path(name, analysis);
                let r_args: Vec<TokenStream> = args
                    .iter()
                    .map(|a| ref_ty(a, ctx))
                    .collect::<Result<_, _>>()?;
                Ok(quote! { #p<#(#r_args),*> })
            } else {
                translate_ty::translate(ty, ctx)
            }
        }
        Ty::Interface(name, args, _)
            if args.is_empty() && analysis.interface_refs.contains_key(name) =>
        {
            Ok(interface_ref_path(name, analysis))
        }
        Ty::List(inner) => {
            let elem = ref_ty(inner, ctx)?;
            Ok(quote! { crate::baml_bridge::ListRef<#elem> })
        }
        Ty::Map { key, value } => {
            // Rule 2: MapRef<K, Ref(V)> uses native K.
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
                t => translate_ty::translate_throws(t, ctx)
                    .unwrap_or_else(|_| quote! { crate::baml_bridge::Value }),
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
                t => translate_ty::translate_throws(t, ctx)
                    .unwrap_or_else(|_| quote! { crate::baml_bridge::Value }),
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

/// Returns the `Arg` type used inside `Into<...>` / `IntoListArg` / `IntoMapArg`
/// / `MaybeArg<...>` for a non-optional BAML type, parameterized with an explicit
/// lifetime (needed in `impl IntoListArg<'_, ...>` or generic method signatures).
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
/// `FooRef::new` constructor is declared and encoded into mixed/arg wire format.
pub(crate) struct MixedParam {
    /// Parameter declaration: `name: impl ...`.
    pub(crate) decl: TokenStream,
    /// Whether `decl` references the named lifetime `'__baml_a`.
    pub(crate) needs_lt: bool,
    /// Optional conversion statement run before the wire closure.
    pub(crate) convert: TokenStream,
    /// Statement encoding this parameter in **mixed mode** (`__w` is `&mut Writer`).
    pub(crate) encode_mixed: TokenStream,
    /// Statement encoding this parameter as a **top-level arg** (`__w` is `&mut Writer`).
    pub(crate) encode_arg: TokenStream,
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
            encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
            encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(&#param, __w); },
        }),
        Ty::Uint8Array => Ok(MixedParam {
            decl: quote! { #param: impl ::std::convert::Into<crate::baml_bridge::BytesArg<#lt>> },
            needs_lt: true,
            convert: quote! { let #param: crate::baml_bridge::BytesArg<#lt> = ::std::convert::Into::into(#param); },
            encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
            encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(&#param, __w); },
        }),
        Ty::Bigint => Ok(MixedParam {
            decl: quote! { #param: impl ::std::convert::Into<crate::baml_bridge::BigIntArg<#lt>> },
            needs_lt: true,
            convert: quote! { let #param: crate::baml_bridge::BigIntArg<#lt> = ::std::convert::Into::into(#param); },
            encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
            encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(&#param, __w); },
        }),
        Ty::Class(name, args) if args.is_empty() && has_class_ref(name, analysis) => {
            let arg_path = class_arg_path(name, analysis);
            Ok(MixedParam {
                decl: quote! { #param: impl ::std::convert::Into<#arg_path<#lt>> },
                needs_lt: true,
                convert: quote! { let #param: #arg_path<#lt> = ::std::convert::Into::into(#param); },
                encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(&#param, __w); },
            })
        }
        Ty::Class(name, args) if !args.is_empty() && has_generic_class_ref(name, analysis) => {
            Ok(MixedParam {
                decl: quote! { #param: impl crate::baml_bridge::EncodeMixed },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(&#param, __w); },
            })
        }
        Ty::Interface(name, args, _)
            if args.is_empty() && analysis.interface_refs.contains_key(name) =>
        {
            Ok(MixedParam {
                decl: quote! { #param: impl crate::baml_bridge::EncodeMixed },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(&#param, __w); },
            })
        }
        Ty::List(inner) => {
            if let (Some(elem_arg), Ok(elem_ref)) =
                (elem_arg_ty_lt(inner, &lt, ctx), ref_ty(inner, ctx))
            {
                return Ok(MixedParam {
                    decl: quote! { #param: impl crate::baml_bridge::IntoListArg<#lt, #elem_arg, #elem_ref> },
                    needs_lt: true,
                    convert: TokenStream::new(),
                    encode_mixed: quote! { crate::baml_bridge::IntoListArg::encode_list_mixed(&#param, __w); },
                    encode_arg: quote! { crate::baml_bridge::IntoListArg::encode_list_arg(&#param, __w); },
                });
            }
            let elem_ref = ref_ty(inner, ctx)?;
            Ok(MixedParam {
                decl: quote! { #param: &crate::baml_bridge::ListRef<#elem_ref> },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#param, __w); },
                encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(#param, __w); },
            })
        }
        Ty::Map { key, value } => {
            let k_ty = translate_ty::translate(key, ctx)?;
            if let (Some(val_arg), Ok(val_ref)) =
                (elem_arg_ty_lt(value, &lt, ctx), ref_ty(value, ctx))
            {
                return Ok(MixedParam {
                    decl: quote! { #param: impl crate::baml_bridge::IntoMapArg<#lt, #k_ty, #val_arg, #val_ref> },
                    needs_lt: true,
                    convert: TokenStream::new(),
                    encode_mixed: quote! { crate::baml_bridge::IntoMapArg::encode_map_mixed(&#param, __w); },
                    encode_arg: quote! { crate::baml_bridge::IntoMapArg::encode_map_arg(&#param, __w); },
                });
            }
            let val_ref = ref_ty(value, ctx)?;
            Ok(MixedParam {
                decl: quote! { #param: &crate::baml_bridge::MapRef<#k_ty, #val_ref> },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#param, __w); },
                encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(#param, __w); },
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
                        encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                        encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(&#param, __w); },
                    });
                }
                let inner_ref = ref_ty(&arms[0], ctx)?;
                return Ok(MixedParam {
                    decl: quote! { #param: ::std::option::Option<&#inner_ref> },
                    needs_lt: false,
                    convert: TokenStream::new(),
                    encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                    encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(&#param, __w); },
                });
            }
            if let Some((leaf, union_enum, nullable)) = concrete_union_for(ty, ctx) {
                let arg_path = union_arg_path(leaf, union_enum, analysis);
                if nullable {
                    return Ok(MixedParam {
                        decl: quote! { #param: impl ::std::convert::Into<crate::baml_bridge::MaybeArg<#arg_path<#lt>>> },
                        needs_lt: true,
                        convert: quote! { let #param: crate::baml_bridge::MaybeArg<#arg_path<#lt>> = ::std::convert::Into::into(#param); },
                        encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                        encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(&#param, __w); },
                    });
                }
                return Ok(MixedParam {
                    decl: quote! { #param: impl ::std::convert::Into<#arg_path<#lt>> },
                    needs_lt: true,
                    convert: quote! { let #param: #arg_path<#lt> = ::std::convert::Into::into(#param); },
                    encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                    encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(&#param, __w); },
                });
            }
            let plain = translate_ty::translate(ty, ctx)?;
            let enc = native::encode_value(ty, &quote! { &#param }, ctx);
            Ok(MixedParam {
                decl: quote! { #param: #plain },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_mixed: enc.clone(),
                encode_arg: quote! { __w.present(); #enc },
            })
        }
        Ty::Future(..) => {
            let fut_ty = ref_ty(ty, ctx)?;
            Ok(MixedParam {
                decl: quote! { #param: &#fut_ty },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#param, __w); },
                encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(#param, __w); },
            })
        }
        Ty::Tuple(items) => {
            let tuple_ref = ref_ty(ty, ctx)?;
            let _ = items;
            Ok(MixedParam {
                decl: quote! { #param: &#tuple_ref },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#param, __w); },
                encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(#param, __w); },
            })
        }
        Ty::Int | Ty::Float | Ty::Bool | Ty::Null | Ty::Enum(_) | Ty::EnumVariant(..) => {
            let plain = translate_ty::translate(ty, ctx)?;
            Ok(MixedParam {
                decl: quote! { #param: #plain },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
                encode_arg: quote! { __w.present(); crate::baml_bridge::EncodeMixed::encode_mixed(&#param, __w); },
            })
        }
        Ty::Class(name, _) if native_opaque(name, analysis) => {
            let plain = translate_ty::type_path(name, analysis);
            Ok(MixedParam {
                decl: quote! { #param: impl ::std::borrow::Borrow<#plain> },
                needs_lt: false,
                convert: quote! { let #param = ::std::borrow::Borrow::<#plain>::borrow(&#param); },
                encode_mixed: quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#param, __w); },
                encode_arg: quote! { crate::baml_bridge::EncodeMixed::encode_arg(#param, __w); },
            })
        }
        _ => {
            let plain = translate_ty::translate(ty, ctx)?;
            let enc = native::encode_value(ty, &quote! { &#param }, ctx);
            Ok(MixedParam {
                decl: quote! { #param: #plain },
                needs_lt: false,
                convert: TokenStream::new(),
                encode_mixed: enc.clone(),
                encode_arg: quote! { __w.present(); #enc },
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

/// Emits mixed-mode encoding of a native Rust field/expression `place` (of type `&RustTy`)
/// belonging to BAML type `ty` (used inside `Foo::encode_mixed` / `FooRef::from_value`).
pub(crate) fn encode_native_mixed(ty: &Ty, place: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Int | Ty::Float | Ty::Bool | Ty::Null => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        Ty::Literal(..) => native::encode_value(ty, place, ctx),
        Ty::Enum(_) | Ty::EnumVariant(..) => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        Ty::String => quote! { __w.value_inline(); __w.str(#place); },
        Ty::Uint8Array => quote! { __w.value_inline(); __w.bytes(#place); },
        Ty::Bigint => quote! { __w.value_inline(); __w.bigint(#place); },
        Ty::Class(name, args) if args.is_empty() && has_class_ref(name, analysis) => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        Ty::Class(name, args) if !args.is_empty() && has_generic_class_ref(name, analysis) => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        Ty::TypeVar(_) => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        Ty::Class(name, _) if native_opaque(name, analysis) => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        Ty::Class(name, _) if analysis.crossing(name) == Some(ClassCrossing::HostValue) => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        Ty::List(inner) => {
            let item = encode_native_mixed(inner, &quote! { __item }, ctx);
            quote! {
                __w.value_inline();
                __w.count((#place).len());
                for __item in #place {
                    #item
                }
            }
        }
        Ty::Map { key, value } => {
            let k = encode_native_mixed(key, &quote! { __k }, ctx);
            let v = encode_native_mixed(value, &quote! { __v }, ctx);
            quote! {
                __w.value_inline();
                __w.count((#place).len());
                for (__k, __v) in #place {
                    #k
                    #v
                }
            }
        }
        Ty::Tuple(items) => {
            let elems = items.iter().enumerate().map(|(i, item)| {
                let idx = syn::Index::from(i);
                encode_native_mixed(item, &quote! { &(#place).#idx }, ctx)
            });
            quote! {
                __w.value_inline();
                #(#elems)*
            }
        }
        Ty::Union(items) => {
            let (arms, has_null) = unions::strip_null(items);
            if arms.is_empty() {
                return TokenStream::new();
            }
            if has_null && arms.len() == 1 {
                let inner = encode_native_mixed(&arms[0], &quote! { __v }, ctx);
                return quote! {
                    match #place {
                        ::std::option::Option::Some(__v) => { __w.bool(true); #inner }
                        ::std::option::Option::None => __w.bool(false),
                    }
                };
            }
            if let Some((_, _, nullable)) = concrete_union_for(ty, ctx) {
                if nullable {
                    return quote! {
                        match #place {
                            ::std::option::Option::Some(__v) => {
                                __w.bool(true);
                                crate::baml_bridge::EncodeMixed::encode_mixed(__v, __w);
                            }
                            ::std::option::Option::None => __w.bool(false),
                        }
                    };
                }
                return quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); };
            }
            native::encode_value(ty, place, ctx)
        }
        _ => native::encode_value(ty, place, ctx),
    }
}

/// Emits mixed-mode encoding for a field of `struct Foo` where the field itself
/// may be `Box<T>` or `Option<Box<T>>` due to recursive containment.
fn encode_struct_field_mixed(
    owner: &Name,
    prop: &ClassProperty,
    field_ident: &proc_macro2::Ident,
    ctx: &TyCtx<'_>,
) -> TokenStream {
    let analysis = ctx.analysis;
    let ty = resolve(&prop.ty, analysis);
    match ty {
        Ty::Union(items) => {
            let (arms, has_null) = unions::strip_null(items);
            if has_null && arms.len() == 1 {
                let inner_ty = &arms[0];
                let boxed = matches!(resolve(inner_ty, analysis), Ty::Class(n, _) if analysis.needs_box(owner, n))
                    || matches!(inner_ty, Ty::TypeAlias(n) if analysis.needs_box(owner, n));
                let scrutinee = if boxed {
                    quote! { self.#field_ident.as_ref() }
                } else {
                    quote! { &self.#field_ident }
                };
                let inner_enc = encode_native_mixed_direct(inner_ty, &quote! { __v }, ctx);
                return quote! {
                    match #scrutinee {
                        ::std::option::Option::Some(__v) => { __w.bool(true); #inner_enc }
                        ::std::option::Option::None => __w.bool(false),
                    }
                };
            }
            encode_native_mixed_direct(&prop.ty, &quote! { &self.#field_ident }, ctx)
        }
        Ty::Class(n, _) if analysis.needs_box(owner, n) => {
            encode_native_mixed_direct(&prop.ty, &quote! { self.#field_ident.as_ref() }, ctx)
        }
        _ => encode_native_mixed_direct(&prop.ty, &quote! { &self.#field_ident }, ctx),
    }
}

fn encode_native_mixed_direct(ty: &Ty, place: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Class(name, args) if args.is_empty() && has_class_ref(name, analysis) => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        Ty::Class(name, args) if !args.is_empty() && has_generic_class_ref(name, analysis) => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        Ty::TypeVar(_) => {
            quote! { crate::baml_bridge::EncodeMixed::encode_mixed(#place, __w); }
        }
        _ => encode_native_mixed(ty, place, ctx),
    }
}

/// Emits the complete Bridge3 companion types for a concrete non-generic
/// `ClassCrossing::Fields` class `name`: `FooRef`, `FooArg<'a>`, getters,
/// setters, constructors, `snapshot`, `downgrade`, methods, and all codec impls.
pub(crate) fn emit_class_ref(
    name: &Name,
    class: &Class,
    properties: &[ClassProperty],
    field_ctx: &TyCtx<'_>,
    ref_method_tokens: &[TokenStream],
) -> TokenStream {
    let analysis = field_ctx.analysis;
    if has_generic_class_ref(name, analysis) {
        return emit_generic_class_ref(name, class, properties, field_ctx);
    }
    if !has_class_ref(name, analysis) {
        return TokenStream::new();
    }
    let class_name = analysis.names.type_name(name);
    let class_ident = idents::ident(class_name);
    let ref_ident = idents::ident(&class_ref_name(name, analysis));
    let arg_ident = idents::ident(&class_arg_name(name, analysis));
    let qualified = library_name(name);
    let sdk_type_idx = analysis.native.type_index_of(name);

    // Collect all BAML method names already emitted on `FooRef` so generated
    // constructor/getter/setter/helper methods never collide (E0592).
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

    // 1. Per-field constructor params, getters, setters, and Foo::encode_mixed body.
    let mut new_params = Vec::new();
    let mut new_needs_lt = false;
    let mut new_converts = Vec::new();
    let mut new_encodes = Vec::new();
    let mut getters_setters = Vec::new();
    let mut value_mixed_fields = Vec::new();

    for (field_idx, prop) in properties.iter().enumerate() {
        let field_idx_u32 = u32::try_from(field_idx).unwrap_or(u32::MAX);
        let field_str = analysis.names.field(name, &prop.name);
        let field_ident = idents::ident(field_str);
        let param_ident = idents::ident(&format!(
            "__arg_{field_idx}_{}",
            field_str.trim_start_matches("r#")
        ));

        // `Foo::encode_mixed` field body
        value_mixed_fields.push(encode_struct_field_mixed(
            name,
            prop,
            &field_ident,
            field_ctx,
        ));

        // Constructor parameter (all fields in declaration order)
        if let Ok(mp) = mixed_param(&param_ident, &prop.ty, field_ctx) {
            new_needs_lt |= mp.needs_lt;
            new_params.push(mp.decl);
            new_converts.push(mp.convert);
            new_encodes.push(mp.encode_mixed);
        } else {
            let plain = translate_ty::translate(&prop.ty, field_ctx)
                .unwrap_or_else(|_| quote! { crate::baml_bridge::Value });
            let enc = native::encode_value(&prop.ty, &quote! { &#param_ident }, field_ctx);
            new_params.push(quote! { #param_ident: #plain });
            new_encodes.push(enc);
        }

        // Getter: `pub fn <field>(&self) -> Result<Ref(field_ty), Error>`
        if let Ok(field_ref_ty) = ref_ty(&prop.ty, field_ctx) {
            let getter_ident = alloc_unique(field_str);
            let decode_expr = decode_ref_dynamic_expr(&prop.ty, field_ctx);
            getters_setters.push(quote! {
                pub fn #getter_ident(&self) -> ::std::result::Result<#field_ref_ty, crate::baml_bridge::Error> {
                    let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                        crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                            ::std::format!("library does not list `{}`", #qualified)
                        ))
                    })?;
                    let __bytes = self.0.field_get_bytes(__type_id, #field_idx_u32)?;
                    let mut __r = crate::baml_bridge::Reader::new(&__bytes, self.0.linked());
                    let __val = #decode_expr?;
                    __r.finish()?;
                    ::std::result::Result::Ok(__val)
                }
            });
        }

        // Setter: Decision 3 (`set_<field>(val)` without Option wrapper + `clear_<field>()` for optionals)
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
        let nullable_union = matches!(resolved_prop, Ty::Union(items) if unions::strip_null(items).1 && unions::strip_null(items).0.len() >= 2);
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
                let enc = mp.encode_mixed;
                getters_setters.push(quote! {
                    pub fn #setter_ident #lt_decl (&self, #decl) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                        #conv
                        let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                            crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                                ::std::format!("library does not list `{}`", #qualified)
                            ))
                        })?;
                        self.0.field_set(__type_id, #field_idx_u32, |__w| {
                            __w.bool(true);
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
                            __w.bool(false);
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
                            __w.bool(true);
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
                            __w.bool(false);
                        })?;
                        ::std::result::Result::Ok(())
                    }
                });
            }
        } else if let Ok(mp) = mixed_param(&val_ident, &prop.ty, field_ctx) {
            let decl = mp.decl;
            let lt_decl = if mp.needs_lt {
                quote! { <'__baml_a> }
            } else {
                TokenStream::new()
            };
            let conv = mp.convert;
            let enc = mp.encode_mixed;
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
                    value.__baml_encode_fields_mixed(__w);
                })?;
                ::std::result::Result::Ok(Self(__handle))
            }

            #[doc = #snap_doc]
            pub fn #snapshot_ident(&self) -> ::std::result::Result<#class_ident, crate::baml_bridge::Error> {
                self.0.decode_snapshot_class::<#class_ident>(#sdk_type_idx)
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

        impl crate::baml_bridge::BamlTypeDesc for #ref_ident {
            fn baml_type_desc(
                linked: &::std::sync::Arc<crate::baml_bridge::Linked>,
            ) -> ::std::result::Result<::std::string::String, crate::baml_bridge::Error> {
                let id = linked.type_id(#sdk_type_idx).ok_or_else(|| {
                    crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                        ::std::format!("library does not list `{}`", #qualified)
                    ))
                })?;
                ::std::result::Result::Ok(::std::format!("{{\"kind\":\"class\",\"id\":{id}}}"))
            }
        }

        impl crate::baml_bridge::BamlTypeDesc for #class_ident {
            fn baml_type_desc(
                linked: &::std::sync::Arc<crate::baml_bridge::Linked>,
            ) -> ::std::result::Result<::std::string::String, crate::baml_bridge::Error> {
                <#ref_ident as crate::baml_bridge::BamlTypeDesc>::baml_type_desc(linked)
            }
        }

        impl crate::baml_bridge::FromObjectHandle for #ref_ident {
            fn from_object_handle_checked(
                handle: &crate::baml_bridge::ObjectHandle,
            ) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::Error> {
                let Some(want) = handle.linked().type_id(#sdk_type_idx) else {
                    return ::std::result::Result::Ok(::std::option::Option::None);
                };
                if handle.type_id()? != ::std::option::Option::Some(want) {
                    return ::std::result::Result::Ok(::std::option::Option::None);
                }
                ::std::result::Result::Ok(::std::option::Option::Some(Self(handle.retain()?)))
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
            fn decode_snapshot_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<#class_ident, crate::baml_bridge::DecodeError> {
                if r.u8()? != crate::baml_bridge::tag::INSTANCE {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                        expected: #qualified,
                        got: "another tag",
                    });
                }
                let id = r.u32()?;
                if !r.is_type(id, #sdk_type_idx)? {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::FqnMismatch {
                        expected: #qualified,
                        got: r.type_name(id).unwrap_or("?").to_string(),
                    });
                }
                <#class_ident as crate::baml_bridge::codec::Decode>::decode(r)
            }
        }

        impl crate::baml_bridge::DecodeRef for #ref_ident {
            fn decode_ref(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let handle = r.handle()?;
                ::std::result::Result::Ok(Self(crate::baml_bridge::ObjectHandle::from_parts(
                    handle,
                    r.linked_arc(),
                )))
            }

            fn decode_ref_dynamic(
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
                w.value_handle(self.0.handle());
            }
            fn encode_arg(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.arg_handle(self.0.handle());
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#ref_ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.value_handle(self.0.handle());
            }
            fn encode_arg(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.arg_handle(self.0.handle());
            }
        }

        impl crate::baml_bridge::codec::EncodeDynamic for #ref_ident {
            fn encode_dynamic(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                let id = w.type_id(#sdk_type_idx);
                crate::baml_bridge::handles::write_ref_handle_dynamic(
                    &self.0,
                    crate::baml_bridge::handle_kind::INSTANCE,
                    id,
                    w,
                );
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

        impl #class_ident {
            #[doc(hidden)]
            pub fn __baml_encode_fields_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                #(#value_mixed_fields)*
            }
        }

        impl crate::baml_bridge::EncodeMixed for #class_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.value_inline();
                self.__baml_encode_fields_mixed(__w);
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#class_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.value_inline();
                self.__baml_encode_fields_mixed(__w);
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
                    Self::Ref(r) => __w.value_handle(r.0.handle()),
                    Self::OwnedRef(r) => __w.value_handle(r.0.handle()),
                }
            }
            fn encode_arg(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                match self {
                    Self::Ref(r) => __w.arg_handle(r.0.handle()),
                    Self::OwnedRef(r) => __w.arg_handle(r.0.handle()),
                    other => {
                        __w.arg_mixed();
                        crate::baml_bridge::EncodeMixed::encode_mixed(other, __w);
                    }
                }
            }
        }
    }
}

/// Emits an expression decoding a `DecodeRef::decode_ref_dynamic` value from `__r`.
pub(crate) fn decode_ref_dynamic_expr(ty: &Ty, ctx: &TyCtx<'_>) -> TokenStream {
    let Ok(rty) = ref_ty(ty, ctx) else {
        return quote! { <crate::baml_bridge::Value as crate::baml_bridge::DecodeRef>::decode_ref_dynamic(&mut __r) };
    };
    quote! { <#rty as crate::baml_bridge::DecodeRef>::decode_ref_dynamic(&mut __r) }
}

/// Emits an expression decoding a `DecodeRef::decode_ref` value from `__r` (typed ref result).
pub(crate) fn decode_ref_typed_expr(ty: &Ty, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Literal(lit, ..) => match lit {
            baml_base::Literal::String(s) => {
                let s = s.as_str();
                quote! { ::std::result::Result::Ok(::std::string::String::from(#s)) }
            }
            baml_base::Literal::Int(i) => quote! { ::std::result::Result::Ok(#i) },
            baml_base::Literal::Bool(b) => quote! { ::std::result::Result::Ok(#b) },
            baml_base::Literal::Float(f) => {
                let f = f.parse::<f64>().unwrap_or(0.0);
                quote! { ::std::result::Result::Ok(#f) }
            }
            baml_base::Literal::Bigint(b) => {
                let s = b.to_string();
                let label = format!("{s}n");
                quote! {
                    {
                        let __value = __r.bigint()?;
                        if __value != <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(#s).unwrap_or_default() {
                            return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                                expected: #label,
                                got: "another bigint",
                            });
                        }
                        ::std::result::Result::Ok(__value)
                    }
                }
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
        let name_str = union_enum.rust_name.as_str();
        quote! {
            impl crate::baml_bridge::SnapshotType for #val_ident {
                type Value = Self;
                fn decode_snapshot_dynamic(
                    r: &mut crate::baml_bridge::Reader<'_>,
                ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                    <Self as crate::baml_bridge::codec::FromDynamic>::from_dynamic(r)?.ok_or(
                        crate::baml_bridge::DecodeError::WrongType {
                            expected: #name_str,
                            got: "another union arm",
                        },
                    )
                }
            }

            impl crate::baml_bridge::DecodeRef for #val_ident {
                fn decode_ref(
                    r: &mut crate::baml_bridge::Reader<'_>,
                ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                    <Self as crate::baml_bridge::codec::Decode>::decode(r)
                }
                fn decode_ref_dynamic(
                    r: &mut crate::baml_bridge::Reader<'_>,
                ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                    <Self as crate::baml_bridge::codec::FromDynamic>::from_dynamic(r)?.ok_or(
                        crate::baml_bridge::DecodeError::WrongType {
                            expected: #name_str,
                            got: "another union arm",
                        },
                    )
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
    // Check that every payload arm has a ref type.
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

    // Compute canonical member indices matching `bex2_boundary` Rule 9!
    let arm_tys_slice: Vec<Ty> = union_enum
        .arms
        .iter()
        .filter_map(|a| match &a.kind {
            UnionArmKind::Payload(ty) => Some(ty.clone()),
            UnionArmKind::Literal(_) => None,
        })
        .collect();
    let flat_canon = native::flat_arms(&arm_tys_slice, analysis);
    let canonical_index_of = |arm_ty: &Ty| -> u32 {
        let target_key = native::shape_of_ty(arm_ty, analysis);
        flat_canon
            .iter()
            .position(|m| native::shape_of_ty(m, analysis) == target_key)
            .and_then(|i| u32::try_from(i).ok())
            .unwrap_or(0)
    };

    let mut ref_variants = Vec::new();
    let mut arg_variants = Vec::new();
    let mut decode_ref_arms = Vec::new();
    let mut decode_dyn_trials = Vec::new();
    let mut encode_ref_mixed_arms = Vec::new();
    let mut encode_ref_dyn_arms = Vec::new();
    let mut encode_val_mixed_arms = Vec::new();
    let mut encode_arg_mixed_arms = Vec::new();
    let mut snapshot_arms = Vec::new();
    let mut snapshot_dyn_trials = Vec::new();
    let mut from_impls = Vec::new();
    let mut seen_from_types = std::collections::HashSet::new();
    let arm_count = union_enum.arms.len();

    for ((arm, (arm_ty, rty)), (_, vty)) in
        union_enum.arms.iter().zip(&arm_ref_tys).zip(&arm_val_tys)
    {
        let variant = idents::ident(&arm.variant);
        let canon_idx = canonical_index_of(arm_ty);

        ref_variants.push(quote! { #variant(#rty) });
        decode_ref_arms.push(quote! {
            #canon_idx => ::std::result::Result::Ok(Self::#variant(
                <#rty as crate::baml_bridge::DecodeRef>::decode_ref(__r)?
            )),
        });
        decode_dyn_trials.push(quote! {
            {
                let __pos = __r.position();
                if let ::std::result::Result::Ok(__v) = <#rty as crate::baml_bridge::DecodeRef>::decode_ref_dynamic(__r) {
                    return ::std::result::Result::Ok(Self::#variant(__v));
                }
                __r.seek(__pos);
            }
        });
        encode_ref_mixed_arms.push(quote! {
            Self::#variant(__v) => {
                __w.u8(crate::baml_bridge::tag::MEMBER);
                __w.u32(#canon_idx);
                crate::baml_bridge::EncodeMixed::encode_mixed(__v, __w);
            }
        });
        encode_ref_dyn_arms.push(quote! {
            Self::#variant(__v) => {
                crate::baml_bridge::codec::EncodeDynamic::encode_dynamic(__v, __w);
            }
        });
        let val_mixed = encode_native_mixed_direct(arm_ty, &quote! { __v }, ctx);
        encode_val_mixed_arms.push(quote! {
            #val_ident::#variant(__v) => {
                __w.u8(crate::baml_bridge::tag::MEMBER);
                __w.u32(#canon_idx);
                #val_mixed
            }
        });
        // Snapshot arm
        let snap_expr = snapshot_ref_arm_expr(arm_ty, &quote! { __v }, ctx);
        snapshot_arms.push(quote! {
            Self::#variant(__v) => ::std::result::Result::Ok(#val_ident::#variant(#snap_expr)),
        });
        snapshot_dyn_trials.push(quote! {
            {
                let __pos = __r.position();
                if let ::std::result::Result::Ok(__v) = <#rty as crate::baml_bridge::SnapshotType>::decode_snapshot_dynamic(__r) {
                    return ::std::result::Result::Ok(#val_ident::#variant(__v));
                }
                __r.seek(__pos);
            }
        });

        // `UArg<'a>` variant + `From` impls for native value & `*Ref` branch
        if let Some(arm_arg) = elem_arg_ty_lt(arm_ty, &quote! { 'a }, ctx) {
            arg_variants.push(quote! { #variant(#arm_arg) });
            encode_arg_mixed_arms.push(quote! {
                Self::#variant(__v) => {
                    __w.u8(crate::baml_bridge::tag::MEMBER);
                    __w.u32(#canon_idx);
                    crate::baml_bridge::EncodeMixed::encode_mixed(__v, __w);
                }
            });
            // Add ergonomic `From` for concrete class/ref/primitive arms (deduplicated).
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
                        fn from(v: &'a ::core::primitive::str) -> Self { Self::#variant(crate::baml_bridge::StringArg::Borrowed(v)) }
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
    let val_name_str = union_enum.rust_name.as_str();
    quote! {
        #ref_derives
        pub enum #ref_ident {
            #(#ref_variants,)*
        }

        impl #ref_ident {
            /// Captures an eager value snapshot of the currently held union branch.
            pub fn snapshot(&self) -> ::std::result::Result<#val_ident, crate::baml_bridge::Error> {
                match self {
                    #(#snapshot_arms)*
                }
            }
        }

        impl crate::baml_bridge::SnapshotType for #ref_ident {
            type Value = #val_ident;
            fn decode_snapshot_dynamic(
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<#val_ident, crate::baml_bridge::DecodeError> {
                #(#snapshot_dyn_trials)*
                ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                    expected: #ref_name_str,
                    got: "another union arm",
                })
            }
        }

        impl crate::baml_bridge::DecodeRef for #ref_ident {
            fn decode_ref(
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let __idx = __r.u32()?;
                match __idx {
                    #(#decode_ref_arms)*
                    __other => ::std::result::Result::Err(
                        crate::baml_bridge::DecodeError::InvalidUnionOptionIndex {
                            union: #ref_name_str,
                            index: __other,
                            arm_count: #arm_count,
                        },
                    ),
                }
            }

            fn decode_ref_dynamic(
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                #(#decode_dyn_trials)*
                ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                    expected: #ref_name_str,
                    got: "another union arm",
                })
            }
        }

        impl crate::baml_bridge::EncodeMixed for #ref_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                match self {
                    #(#encode_ref_mixed_arms)*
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
                match self {
                    #(#encode_ref_dyn_arms)*
                }
            }
        }

        impl crate::baml_bridge::codec::FromDynamic for #ref_ident {
            fn from_dynamic(
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __pos = __r.position();
                match <Self as crate::baml_bridge::DecodeRef>::decode_ref_dynamic(__r) {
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
            fn decode_snapshot_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::FromDynamic>::from_dynamic(r)?.ok_or(
                    crate::baml_bridge::DecodeError::WrongType {
                        expected: #val_name_str,
                        got: "another union arm",
                    },
                )
            }
        }

        impl crate::baml_bridge::DecodeRef for #val_ident {
            fn decode_ref(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::Decode>::decode(r)
            }
            fn decode_ref_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::FromDynamic>::from_dynamic(r)?.ok_or(
                    crate::baml_bridge::DecodeError::WrongType {
                        expected: #val_name_str,
                        got: "another union arm",
                    },
                )
            }
        }

        impl crate::baml_bridge::EncodeMixed for #val_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                match self {
                    #(#encode_val_mixed_arms)*
                }
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#val_ident {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                crate::baml_bridge::EncodeMixed::encode_mixed(*self, __w);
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
                    #(#encode_arg_mixed_arms)*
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
        Ty::Union(items) => {
            let (arms, _) = unions::strip_null(items);
            arms.iter().all(|a| ref_ty_is_eq_hash(a, ctx))
        }
        _ => true,
    }
}

fn snapshot_ref_arm_expr(arm_ty: &Ty, binding: &TokenStream, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    match resolve(arm_ty, analysis) {
        Ty::Int | Ty::Float | Ty::Bool | Ty::Null | Ty::Enum(_) | Ty::EnumVariant(..) => {
            quote! { *#binding }
        }
        Ty::String | Ty::Bigint => quote! { #binding.snapshot()? },
        Ty::Uint8Array | Ty::List(_) | Ty::Map { .. } | Ty::Tuple(_) => {
            quote! { #binding.snapshot()? }
        }
        Ty::Class(name, args) if args.is_empty() && has_class_ref(name, analysis) => {
            quote! { #binding.snapshot()? }
        }
        _ => quote! { ::std::clone::Clone::clone(#binding) },
    }
}

/// Emits `DecodeRef`, `EncodeMixed`, `SnapshotType`, `DecodeMapKey`, and
/// `MapKeyInput` for a generated native enum.
pub(crate) fn emit_enum_ref_impls(name: &Name, enum_: &Enum, analysis: &Analysis) -> TokenStream {
    let ident = idents::ident(analysis.names.type_name(name));
    let qualified = library_name(name);
    let sdk_type_idx = analysis.native.type_index_of(name);
    let _ = enum_;
    quote! {
        impl crate::baml_bridge::SnapshotType for #ident {
            type Value = Self;
            fn decode_snapshot_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::FromDynamic>::from_dynamic(r)?.ok_or(
                    crate::baml_bridge::DecodeError::WrongType {
                        expected: #qualified,
                        got: "another tag",
                    },
                )
            }
        }

        impl crate::baml_bridge::DecodeRef for #ident {
            fn decode_ref(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::Decode>::decode(r)
            }

            fn decode_ref_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::FromDynamic>::from_dynamic(r)?.ok_or(
                    crate::baml_bridge::DecodeError::WrongType {
                        expected: #qualified,
                        got: "another tag",
                    },
                )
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
                if r.u8()? != crate::baml_bridge::tag::ENUM {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                        expected: #qualified,
                        got: "another tag",
                    });
                }
                let id = r.u32()?;
                if !r.is_type(id, #sdk_type_idx)? {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::FqnMismatch {
                        expected: #qualified,
                        got: r.type_name(id).unwrap_or("?").to_string(),
                    });
                }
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
    let qualified = library_name(name);
    let sdk_type_idx = analysis.native.type_index_of(name);
    quote! {
        impl crate::baml_bridge::SnapshotType for #ident {
            type Value = Self;
            fn decode_snapshot_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::FromDynamic>::from_dynamic(r)?.ok_or(
                    crate::baml_bridge::DecodeError::WrongType {
                        expected: #qualified,
                        got: "another tag",
                    },
                )
            }
        }

        impl crate::baml_bridge::DecodeRef for #ident {
            fn decode_ref(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::Decode>::decode(r)
            }

            fn decode_ref_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let pos = r.position();
                match r.u8()? {
                    crate::baml_bridge::tag::REF_HANDLE => {
                        let id_pos = r.position();
                        let id = r.u64()?;
                        let _kind = r.u8()?;
                        let type_id = r.u32()?;
                        if !r.is_type(type_id, #sdk_type_idx)? {
                            return ::std::result::Result::Err(crate::baml_bridge::DecodeError::FqnMismatch {
                                expected: #qualified,
                                got: r.type_name(type_id).unwrap_or("?").to_string(),
                            });
                        }
                        let handle = r.adopt_handle(id_pos, id)?;
                        ::std::result::Result::Ok(Self(handle))
                    }
                    _ => {
                        r.seek(pos);
                        <Self as crate::baml_bridge::codec::FromDynamic>::from_dynamic(r)?.ok_or(
                            crate::baml_bridge::DecodeError::WrongType {
                                expected: #qualified,
                                got: "another tag",
                            },
                        )
                    }
                }
            }
        }

        impl crate::baml_bridge::EncodeMixed for #ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.handle(&self.0);
            }
            fn encode_arg(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.arg_handle(&self.0);
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.handle(&self.0);
            }
            fn encode_arg(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.arg_handle(&self.0);
            }
        }
    }
}

/// Emits companion `<Alias>Ref` / `<Alias>Arg<'a>` type aliases when a user
/// defines a non-recursive type alias to a concrete union or concrete `Fields` class
/// (e.g. `type Billing = FreePlan | ProPlan` -> `pub type BillingRef = FreePlanOrProPlanRef;`).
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

fn ty_has_type_var(ty: &Ty) -> bool {
    match ty {
        Ty::TypeVar(_) => true,
        Ty::List(inner) => ty_has_type_var(inner),
        Ty::Map { key, value } => ty_has_type_var(key) || ty_has_type_var(value),
        Ty::Tuple(items) | Ty::Union(items) => items.iter().any(ty_has_type_var),
        Ty::Class(_, args) | Ty::Interface(_, args, _) => args.iter().any(ty_has_type_var),
        Ty::Future(v, e) => ty_has_type_var(v) || ty_has_type_var(e),
        _ => false,
    }
}

/// Decodes a field of a generic class from `baml_lib_snapshot` bytes, where
/// positions typed by a class type parameter are self-describing (`encode::dynamic`)
/// while concrete field positions are typed (`encode::typed`).
fn decode_generic_snapshot_ty(ty: &Ty, ctx: &TyCtx<'_>) -> TokenStream {
    match resolve(ty, ctx.analysis) {
        Ty::TypeVar(v) => {
            let ident = idents::ident(v.as_str());
            quote! { <#ident as crate::baml_bridge::SnapshotType>::decode_snapshot_dynamic(__r)? }
        }
        Ty::List(inner) if ty_has_type_var(inner) => {
            let elem = decode_generic_snapshot_ty(inner, ctx);
            quote! {{
                let __n = __r.count()?;
                let mut __items = ::std::vec::Vec::with_capacity(__r.capacity(__n));
                for _ in 0..__n { __items.push(#elem); }
                __items
            }}
        }
        Ty::Map { value, .. } if ty_has_type_var(value) => {
            let val = decode_generic_snapshot_ty(value, ctx);
            quote! {{
                let __n = __r.count()?;
                let mut __map = crate::baml_bridge::Map::with_capacity(__r.capacity(__n));
                for _ in 0..__n {
                    let __key = __r.string()?;
                    let __value = #val;
                    __map.insert(__key, __value);
                }
                __map
            }}
        }
        Ty::Tuple(items) if items.iter().any(ty_has_type_var) => {
            let parts = items.iter().map(|t| decode_generic_snapshot_ty(t, ctx));
            quote! { (#(#parts,)*) }
        }
        Ty::Union(items) if items.iter().any(ty_has_type_var) => {
            let (arms, had_null) = crate::unions::strip_null(items);
            if had_null && arms.len() == 1 {
                let inner = decode_generic_snapshot_ty(&arms[0], ctx);
                quote! {
                    if __r.bool()? {
                        ::std::option::Option::Some(#inner)
                    } else {
                        ::std::option::Option::None
                    }
                }
            } else {
                crate::native::decode(ty, ctx)
            }
        }
        _ => crate::native::decode(ty, ctx),
    }
}

/// Emits a codec-carrying invariant generic handle struct (`pub struct BoxRef<T>`)
/// backed by `baml_lib_alloc_typed`, `baml_lib_field_get`, and `baml_lib_field_set`.
fn emit_generic_class_ref(
    name: &Name,
    class: &Class,
    properties: &[ClassProperty],
    field_ctx: &TyCtx<'_>,
) -> TokenStream {
    let analysis = field_ctx.analysis;
    let class_name = analysis.names.type_name(name);
    let class_ident = idents::ident(class_name);
    let ref_ident = idents::ident(&class_ref_name(name, analysis));
    let qualified = library_name(name);
    let sdk_type_idx = analysis.native.type_index_of(name);
    let g_params = analysis.native.class_params(name);
    let g_idents: Vec<proc_macro2::Ident> = g_params.iter().map(|p| idents::ident(p)).collect();

    // Ensure every field translates cleanly in ref mode before emitting.
    for prop in properties {
        if ref_ty(&prop.ty, field_ctx).is_err() {
            return TokenStream::new();
        }
    }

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
    let mut value_mixed_fields = Vec::new();
    let mut snap_field_decodes = Vec::new();

    for (field_idx, prop) in properties.iter().enumerate() {
        let field_idx_u32 = u32::try_from(field_idx).unwrap_or(u32::MAX);
        let field_str = analysis.names.field(name, &prop.name);
        let field_ident = idents::ident(field_str);
        let param_ident = idents::ident(&format!(
            "__arg_{field_idx}_{}",
            field_str.trim_start_matches("r#")
        ));

        value_mixed_fields.push(encode_struct_field_mixed(
            name,
            prop,
            &field_ident,
            field_ctx,
        ));
        let snap_boxed = translate_ty::translate(&prop.ty, field_ctx)
            .map(|ty| ty.to_string().starts_with(":: std :: boxed :: Box <"))
            .unwrap_or(false);
        let snap_val = decode_generic_snapshot_ty(&prop.ty, field_ctx);
        if snap_boxed {
            snap_field_decodes.push(quote! { #field_ident: ::std::boxed::Box::new(#snap_val) });
        } else {
            snap_field_decodes.push(quote! { #field_ident: #snap_val });
        }

        let is_type_var_field = matches!(resolve(&prop.ty, analysis), Ty::TypeVar(_));
        if is_type_var_field {
            new_params.push(quote! { #param_ident: impl crate::baml_bridge::EncodeMixed });
            new_encodes.push(
                quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param_ident, __w); },
            );
        } else if let Ok(mp) = mixed_param(&param_ident, &prop.ty, field_ctx) {
            new_needs_lt |= mp.needs_lt;
            new_params.push(mp.decl);
            new_converts.push(mp.convert);
            new_encodes.push(mp.encode_mixed);
        } else {
            new_params.push(quote! { #param_ident: impl crate::baml_bridge::EncodeMixed });
            new_encodes.push(
                quote! { crate::baml_bridge::EncodeMixed::encode_mixed(&#param_ident, __w); },
            );
        }

        if let Ok(field_ref_ty) = ref_ty(&prop.ty, field_ctx) {
            let getter_ident = alloc_unique(field_str);
            let decode_expr = decode_ref_dynamic_expr(&prop.ty, field_ctx);
            let where_clause = quote! { where #(#g_idents: crate::baml_bridge::DecodeRef),* };
            getters_setters.push(quote! {
                pub fn #getter_ident(&self) -> ::std::result::Result<#field_ref_ty, crate::baml_bridge::Error>
                #where_clause
                {
                    let __type_id = self.0.linked().type_id(#sdk_type_idx).ok_or_else(|| {
                        crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                            ::std::format!("library does not list `{}`", #qualified)
                        ))
                    })?;
                    let __bytes = self.0.field_get_bytes(__type_id, #field_idx_u32)?;
                    let mut __r = crate::baml_bridge::Reader::new(&__bytes, self.0.linked());
                    let __val = #decode_expr?;
                    __r.finish()?;
                    ::std::result::Result::Ok(__val)
                }
            });
        }

        let raw_stem = field_str.trim_start_matches("r#");
        let setter_ident = alloc_unique(&format!("set_{raw_stem}"));
        let val_ident = format_ident!("value");
        if is_type_var_field {
            getters_setters.push(quote! {
                pub fn #setter_ident(
                    &self,
                    value: impl crate::baml_bridge::EncodeMixed,
                ) -> ::std::result::Result<(), crate::baml_bridge::Error> {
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
            });
        } else if let Ok(mp) = mixed_param(&val_ident, &prop.ty, field_ctx) {
            let decl = mp.decl;
            let lt_decl = if mp.needs_lt {
                quote! { <'__baml_a> }
            } else {
                TokenStream::new()
            };
            let conv = mp.convert;
            let enc = mp.encode_mixed;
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

    let new_lt_decl = if new_needs_lt {
        quote! { <'__baml_a> }
    } else {
        TokenStream::new()
    };
    let arg_desc_exprs: Vec<TokenStream> = g_idents
        .iter()
        .map(|g| quote! { <#g as crate::baml_bridge::BamlTypeDesc>::baml_type_desc(__linked)? })
        .collect();

    let phantom_ty = if g_idents.len() == 1 {
        let g0 = &g_idents[0];
        quote! { ::core::marker::PhantomData<fn(#g0) -> #g0> }
    } else {
        quote! { ::core::marker::PhantomData<fn(#(#g_idents),*) -> (#(#g_idents),*)> }
    };

    quote! {
        /// Live invariant generic handle to a BAML generic class instance on `bex2_heap`.
        pub struct #ref_ident<#(#g_idents),*>(
            crate::baml_bridge::ObjectHandle,
            #phantom_ty,
        );

        impl<#(#g_idents),*> ::std::clone::Clone for #ref_ident<#(#g_idents),*> {
            fn clone(&self) -> Self {
                Self(::std::clone::Clone::clone(&self.0), ::core::marker::PhantomData)
            }
        }

        impl<#(#g_idents),*> ::core::cmp::PartialEq for #ref_ident<#(#g_idents),*> {
            fn eq(&self, other: &Self) -> ::core::primitive::bool {
                self.0 == other.0
            }
        }

        impl<#(#g_idents),*> ::core::cmp::Eq for #ref_ident<#(#g_idents),*> {}

        impl<#(#g_idents),*> ::core::hash::Hash for #ref_ident<#(#g_idents),*> {
            fn hash<__H: ::core::hash::Hasher>(&self, state: &mut __H) {
                ::core::hash::Hash::hash(&self.0, state);
            }
        }

        impl<#(#g_idents),*> ::std::fmt::Debug for #ref_ident<#(#g_idents),*> {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Debug::fmt(&self.0, f)
            }
        }

        impl<#(#g_idents),*> #ref_ident<#(#g_idents),*> {
            /// Allocates a new live generic instance on `bex2_heap` via `baml_lib_alloc_typed`.
            pub fn #ctor_ident #new_lt_decl (#(#new_params),*) -> ::std::result::Result<Self, crate::baml_bridge::Error>
            where
                #(#g_idents: crate::baml_bridge::BamlTypeDesc),*
            {
                #(#new_converts)*
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                let __linked = __lib.linked();
                let __type_json = <Self as crate::baml_bridge::BamlTypeDesc>::baml_type_desc(__linked)?;
                let __handle = crate::baml_bridge::ObjectHandle::alloc_typed(__linked, &__type_json, |__w| {
                    #(#new_encodes)*
                })?;
                ::std::result::Result::Ok(Self(__handle, ::core::marker::PhantomData))
            }

            /// Allocates a live generic instance from a Rust value snapshot via `baml_lib_alloc_typed`.
            pub fn #from_value_ident(
                value: &#class_ident<#(<#g_idents as crate::baml_bridge::SnapshotType>::Value),*>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::Error>
            where
                #(#g_idents: crate::baml_bridge::BamlTypeDesc + crate::baml_bridge::SnapshotType,
                  <#g_idents as crate::baml_bridge::SnapshotType>::Value: crate::baml_bridge::BamlValue + crate::baml_bridge::EncodeMixed),*
            {
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                let __linked = __lib.linked();
                let __type_json = <Self as crate::baml_bridge::BamlTypeDesc>::baml_type_desc(__linked)?;
                let __handle = crate::baml_bridge::ObjectHandle::alloc_typed(__linked, &__type_json, |__w| {
                    value.__baml_encode_fields_mixed(__w);
                })?;
                ::std::result::Result::Ok(Self(__handle, ::core::marker::PhantomData))
            }

            /// Captures an eager Rust value snapshot of this live generic instance.
            #[allow(unused_variables)]
            pub fn #snapshot_ident(
                &self,
            ) -> ::std::result::Result<#class_ident<#(<#g_idents as crate::baml_bridge::SnapshotType>::Value),*>, crate::baml_bridge::Error>
            where
                #(#g_idents: crate::baml_bridge::SnapshotType,
                  <#g_idents as crate::baml_bridge::SnapshotType>::Value: crate::baml_bridge::BamlValue + crate::baml_bridge::codec::Decode),*
            {
                let __bytes = self.0.snapshot_bytes()?;
                let mut __r_val = crate::baml_bridge::Reader::new(&__bytes, self.0.linked());
                let __r = &mut __r_val;
                if __r.u8()? != crate::baml_bridge::tag::INSTANCE {
                    return ::std::result::Result::Err(crate::baml_bridge::Error::Decode(
                        crate::baml_bridge::DecodeError::WrongType {
                            expected: #qualified,
                            got: "another tag",
                        },
                    ));
                }
                let __id = __r.u32()?;
                if !__r.is_type(__id, #sdk_type_idx)? {
                    return ::std::result::Result::Err(crate::baml_bridge::Error::Decode(
                        crate::baml_bridge::DecodeError::FqnMismatch {
                            expected: #qualified,
                            got: __r.type_name(__id).unwrap_or("?").to_string(),
                        },
                    ));
                }
                let __out = #class_ident { #(#snap_field_decodes,)* };
                __r.finish()?;
                ::std::result::Result::Ok(__out)
            }

            pub fn #downgrade_ident(&self) -> ::std::result::Result<crate::baml_bridge::WeakRef<Self>, crate::baml_bridge::HandleError> {
                <Self as crate::baml_bridge::RefObject>::downgrade(self)
            }

            pub fn #repr_ident(&self) -> ::std::result::Result<::std::string::String, crate::baml_bridge::HandleError> {
                self.0.repr()
            }

            #(#getters_setters)*
        }

        impl<#(#g_idents: crate::baml_bridge::BamlTypeDesc),*> crate::baml_bridge::BamlTypeDesc for #ref_ident<#(#g_idents),*> {
            fn baml_type_desc(
                __linked: &::std::sync::Arc<crate::baml_bridge::Linked>,
            ) -> ::std::result::Result<::std::string::String, crate::baml_bridge::Error> {
                let __id = __linked.type_id(#sdk_type_idx).ok_or_else(|| {
                    crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                        ::std::format!("library does not list `{}`", #qualified)
                    ))
                })?;
                let __args: ::std::vec::Vec<::std::string::String> = ::std::vec![#(#arg_desc_exprs),*];
                ::std::result::Result::Ok(::std::format!(
                    "{{\"kind\":\"class\",\"id\":{__id},\"args\":[{}]}}",
                    __args.join(",")
                ))
            }
        }

        impl<#(#g_idents),*> crate::baml_bridge::RefObject for #ref_ident<#(#g_idents),*> {
            fn object_handle(&self) -> &crate::baml_bridge::ObjectHandle {
                &self.0
            }
            fn from_object_handle(
                handle: crate::baml_bridge::ObjectHandle,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                ::std::result::Result::Ok(Self(handle, ::core::marker::PhantomData))
            }
            fn expected_handle_kind() -> ::core::primitive::u8 {
                crate::baml_bridge::handle_kind::INSTANCE
            }
            fn expected_type_name() -> ::std::option::Option<&'static ::core::primitive::str> {
                ::std::option::Option::Some(#qualified)
            }
        }

        impl<#(#g_idents),*> crate::baml_bridge::DecodeRef for #ref_ident<#(#g_idents),*> {
            fn decode_ref(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let handle = r.handle()?;
                ::std::result::Result::Ok(Self(
                    crate::baml_bridge::ObjectHandle::from_parts(handle, r.linked_arc()),
                    ::core::marker::PhantomData,
                ))
            }

            fn decode_ref_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let handle = crate::baml_bridge::handles::read_ref_instance_dynamic(
                    r,
                    #sdk_type_idx,
                    #qualified,
                )?;
                ::std::result::Result::Ok(Self(handle, ::core::marker::PhantomData))
            }
        }

        impl<#(#g_idents),*> crate::baml_bridge::EncodeMixed for #ref_ident<#(#g_idents),*> {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.value_handle(self.0.handle());
            }
            fn encode_arg(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.arg_handle(self.0.handle());
            }
        }

        impl<#(#g_idents),*> crate::baml_bridge::EncodeMixed for &#ref_ident<#(#g_idents),*> {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.value_handle(self.0.handle());
            }
            fn encode_arg(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.arg_handle(self.0.handle());
            }
        }

        impl<#(#g_idents: crate::baml_bridge::BamlValue + crate::baml_bridge::EncodeMixed),*> #class_ident<#(#g_idents),*> {
            #[doc(hidden)]
            pub fn __baml_encode_fields_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                #(#value_mixed_fields)*
            }
        }

        impl<#(#g_idents: crate::baml_bridge::BamlValue + crate::baml_bridge::EncodeMixed),*> crate::baml_bridge::EncodeMixed for #class_ident<#(#g_idents),*> {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.value_inline();
                self.__baml_encode_fields_mixed(__w);
            }
        }

        impl<#(#g_idents: crate::baml_bridge::BamlValue + crate::baml_bridge::EncodeMixed),*> crate::baml_bridge::EncodeMixed for &#class_ident<#(#g_idents),*> {
            fn encode_mixed(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.value_inline();
                self.__baml_encode_fields_mixed(__w);
            }
        }
    }
}

/// Emits a Bridge3 `<Interface>Ref` live handle struct for a non-generic BAML
/// interface, with dynamic name-based field getters/setters (`baml_lib_field_{get,set}_by_name`),
/// dynamic interface method dispatch, and `downcast::<ConcreteRef>()`.
pub(crate) fn emit_interface_ref(name: &Name, iface: &Interface, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let leaf = interface_ref_leaf(name);
    let ref_name = avoid_leaf_type_collision(&leaf, format!("{}Ref", name.name()), analysis);
    let ref_ident = idents::ident(&ref_name);
    let qualified = library_name(name);

    let mut used_methods: std::collections::HashSet<String> =
        ["downcast", "downgrade", "repr", "object_handle"]
            .into_iter()
            .map(str::to_string)
            .collect();
    let mut alloc_unique = |base: &str| -> proc_macro2::Ident {
        let mut candidate = base.to_string();
        while used_methods.contains(&candidate) {
            candidate.push('_');
        }
        used_methods.insert(candidate.clone());
        idents::ident(&candidate)
    };

    let mut members = Vec::new();

    for prop in &iface.fields {
        let wire = prop.name.as_str();
        if let Ok(field_ref_ty) = ref_ty(&prop.ty, ctx) {
            let getter_ident = alloc_unique(wire);
            let decode_expr = decode_ref_dynamic_expr(&prop.ty, ctx);
            members.push(quote! {
                pub fn #getter_ident(&self) -> ::std::result::Result<#field_ref_ty, crate::baml_bridge::Error> {
                    let __bytes = self.0.field_get_by_name_bytes(#wire)?;
                    let mut __r = crate::baml_bridge::Reader::new(&__bytes, self.0.linked());
                    let __val = #decode_expr?;
                    __r.finish()?;
                    ::std::result::Result::Ok(__val)
                }
            });
        }
        let val_ident = format_ident!("value");
        if let Ok(mp) = mixed_param(&val_ident, &prop.ty, ctx) {
            let setter_ident = alloc_unique(&format!("set_{wire}"));
            let decl = mp.decl;
            let lt_decl = if mp.needs_lt {
                quote! { <'__baml_a> }
            } else {
                TokenStream::new()
            };
            let conv = mp.convert;
            let enc = mp.encode_mixed;
            members.push(quote! {
                pub fn #setter_ident #lt_decl (&self, #decl) -> ::std::result::Result<(), crate::baml_bridge::Error> {
                    #conv
                    self.0.field_set_by_name(#wire, |__w| {
                        #enc
                    })?;
                    ::std::result::Result::Ok(())
                }
            });
        }
    }

    for m in &iface.methods {
        if !m.is_instance || !m.function.generic_params.is_empty() {
            continue;
        }
        let Ok(ret_rty) = ref_ty(&m.function.return_type, ctx) else {
            continue;
        };
        let wire_method = m.function.name.as_str();
        let method_ident = alloc_unique(wire_method);
        let mut param_decls = Vec::new();
        let mut param_convs = Vec::new();
        let mut param_encs = Vec::new();
        let mut needs_lt = false;
        let mut ok = true;
        for (idx, arg) in m.function.arguments.iter().enumerate() {
            let pid = idents::ident(&format!("__arg_{idx}_{}", arg.name.as_str()));
            if let Ok(mp) = mixed_param(&pid, &arg.ty, ctx) {
                needs_lt |= mp.needs_lt;
                param_decls.push(mp.decl);
                param_convs.push(mp.convert);
                param_encs.push(mp.encode_arg);
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let lt_decl = if needs_lt {
            quote! { <'__baml_a> }
        } else {
            TokenStream::new()
        };
        match analysis.client_mode {
            crate::ClientMode::Sync => {
                members.push(quote! {
                    pub fn #method_ident #lt_decl (&self #(, #param_decls)*) -> ::std::result::Result<#ret_rty, crate::baml_bridge::Error> {
                        #(#param_convs)*
                        self.0.call_iface_method_sync::<#ret_rty>(#qualified, #wire_method, |__w| {
                            #(#param_encs)*
                        })
                    }
                });
            }
            crate::ClientMode::Async => {
                members.push(quote! {
                    pub async fn #method_ident #lt_decl (&self #(, #param_decls)*) -> ::std::result::Result<#ret_rty, crate::baml_bridge::Error> {
                        #(#param_convs)*
                        self.0.call_iface_method_async::<#ret_rty>(#qualified, #wire_method, |__w| {
                            #(#param_encs)*
                        }).await
                    }
                });
            }
        }
    }

    quote! {
        /// Live Bridge3 handle to any BAML instance implementing interface `#qualified`.
        #[derive(Clone, PartialEq, Eq, Hash)]
        pub struct #ref_ident(crate::baml_bridge::ObjectHandle);

        impl #ref_ident {
            /// Downcasts this interface handle to a concrete `*Ref` handle if the
            /// underlying runtime instance is of type `T`.
            pub fn downcast<T: crate::baml_bridge::FromObjectHandle>(
                &self,
            ) -> ::std::result::Result<::std::option::Option<T>, crate::baml_bridge::Error> {
                T::from_object_handle_checked(&self.0)
            }

            pub fn downgrade(&self) -> ::std::result::Result<crate::baml_bridge::WeakRef<Self>, crate::baml_bridge::HandleError> {
                <Self as crate::baml_bridge::RefObject>::downgrade(self)
            }

            pub fn repr(&self) -> ::std::result::Result<::std::string::String, crate::baml_bridge::HandleError> {
                self.0.repr()
            }

            #(#members)*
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

        impl crate::baml_bridge::DecodeRef for #ref_ident {
            fn decode_ref(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::DecodeRef>::decode_ref_dynamic(r)
            }

            fn decode_ref_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let (handle, _tid) = crate::baml_bridge::handles::read_ref_handle_dynamic(
                    r,
                    crate::baml_bridge::handle_kind::INSTANCE,
                )?;
                ::std::result::Result::Ok(Self(handle))
            }
        }

        impl crate::baml_bridge::EncodeMixed for #ref_ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                let tid = self.0.type_id().ok().flatten().unwrap_or(u32::MAX);
                crate::baml_bridge::handles::write_ref_handle_dynamic(
                    &self.0,
                    crate::baml_bridge::handle_kind::INSTANCE,
                    tid,
                    w,
                );
            }
            fn encode_arg(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.arg_handle(self.0.handle());
            }
        }

        impl crate::baml_bridge::EncodeMixed for &#ref_ident {
            fn encode_mixed(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                crate::baml_bridge::EncodeMixed::encode_mixed(*self, w);
            }
            fn encode_arg(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                w.arg_handle(self.0.handle());
            }
        }

        impl crate::baml_bridge::codec::Encode for #ref_ident {
            fn encode(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                crate::baml_bridge::EncodeMixed::encode_mixed(self, w);
            }
        }

        impl crate::baml_bridge::codec::Decode for #ref_ident {
            fn decode(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::DecodeRef>::decode_ref(r)
            }
        }

        impl crate::baml_bridge::codec::EncodeDynamic for #ref_ident {
            fn encode_dynamic(&self, w: &mut crate::baml_bridge::Writer<'_>) {
                crate::baml_bridge::EncodeMixed::encode_mixed(self, w);
            }
        }

        impl crate::baml_bridge::codec::FromDynamic for #ref_ident {
            fn from_dynamic(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __pos = r.position();
                match <Self as crate::baml_bridge::DecodeRef>::decode_ref_dynamic(r) {
                    ::std::result::Result::Ok(v) => ::std::result::Result::Ok(::std::option::Option::Some(v)),
                    ::std::result::Result::Err(_) => {
                        r.seek(__pos);
                        ::std::result::Result::Ok(::std::option::Option::None)
                    }
                }
            }
        }
    }
}

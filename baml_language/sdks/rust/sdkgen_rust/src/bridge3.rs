//! Bridge3 Rust SDK code generation (Format v7 flat single-type handle-only protocol):
//! - Concrete and generic BAML classes emit ONE handle struct (`pub struct Person(ObjectHandle)`).
//! - Unions emit ONE Rust enum (`pub enum Billing { FreePlan(FreePlan), ProPlan(ProPlan) }`).
//! - `string`, `uint8array`, and `bigint` cross inline as `String`, `Vec<u8>`, `BigInt`.
//! - Lists, maps, tuples, futures, and functions cross strictly as handles
//!   (`ListRef<T>`, `MapRef<K, V>`, `TupleRef<...>`, `FutureRef<T, E>`, `FnRef<...>`).
//! - No `*Ref` / `*Arg` split, no plain `serde` value structs, no `from_rust`/`to_rust`,
//!   and no implicit temp-handle auto-allocation.

use std::collections::HashSet;

use baml_sdkgen_types::{Class, ClassCrossing, ClassProperty, Enum, Name, Ty};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::{
    SkipWarning,
    analyze::Analysis,
    idents,
    native::{self, library_name},
    translate_ty::{self, TyCtx, Unsupported},
    unions::{self, UnionArmKind},
};

/// Resolves non-recursive user aliases (except `baml.json.json`).
pub(crate) fn resolve<'a>(ty: &'a Ty, analysis: &'a Analysis) -> &'a Ty {
    let mut cur = ty;
    let mut hops = 0;
    while let Ty::TypeAlias(name) = cur {
        if translate_ty::is_canonical_json(name) || analysis.is_recursive_alias(name) {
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

/// Translates a BAML type `ty` to its single canonical native Rust type.
pub(crate) fn ref_ty(ty: &Ty, ctx: &TyCtx<'_>) -> Result<TokenStream, Unsupported> {
    let analysis = ctx.analysis;
    match ty {
        Ty::Int => Ok(quote! { ::core::primitive::i64 }),
        Ty::Float => Ok(quote! { ::core::primitive::f64 }),
        Ty::Bool => Ok(quote! { ::core::primitive::bool }),
        Ty::Null | Ty::Never => Ok(quote! { () }),
        Ty::String => Ok(quote! { ::std::string::String }),
        Ty::Uint8Array => Ok(quote! { ::std::vec::Vec<::core::primitive::u8> }),
        Ty::Bigint => Ok(quote! { crate::baml_bridge::BigInt }),
        Ty::Literal(lit, ..) => Ok(match lit {
            baml_base::Literal::String(_) => quote! { ::std::string::String },
            baml_base::Literal::Int(_) => quote! { ::core::primitive::i64 },
            baml_base::Literal::Float(_) => quote! { ::core::primitive::f64 },
            baml_base::Literal::Bool(_) => quote! { ::core::primitive::bool },
            baml_base::Literal::Bigint(_) => quote! { crate::baml_bridge::BigInt },
        }),
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            if !analysis.is_emitted(name) {
                return Err(Unsupported {
                    reason: format!("references skipped or unknown type `{name}`"),
                });
            }
            Ok(translate_ty::type_path(name, analysis))
        }
        Ty::Class(name, args) => {
            if native::is_host_callable(name) {
                Ok(quote! { crate::baml_bridge::HostCallable })
            } else if analysis.crossing(name) == Some(ClassCrossing::HostValue) {
                Ok(quote! { crate::baml_bridge::HostValue })
            } else {
                if !analysis.is_emitted(name) {
                    return Err(Unsupported {
                        reason: format!("references skipped or unknown type `{name}`"),
                    });
                }
                let path = translate_ty::type_path(name, analysis);
                if args.is_empty() {
                    Ok(path)
                } else {
                    let translated = args
                        .iter()
                        .map(|arg| ref_ty(arg, ctx))
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(quote! { #path<#(#translated),*> })
                }
            }
        }
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => {
            Ok(quote! { crate::baml_bridge::Json })
        }
        Ty::TypeAlias(name) => {
            if !analysis.is_emitted(name) {
                return Err(Unsupported {
                    reason: format!("references skipped or unknown type `{name}`"),
                });
            }
            Ok(translate_ty::type_path(name, analysis))
        }
        Ty::List(inner) => {
            let elem = ref_ty(inner, ctx)?;
            Ok(quote! { crate::baml_bridge::ListRef<#elem> })
        }
        Ty::Map { key, value } => {
            let k = ref_ty(key, ctx)?;
            let v = ref_ty(value, ctx)?;
            Ok(quote! { crate::baml_bridge::MapRef<#k, #v> })
        }
        Ty::Tuple(items) => {
            if items.is_empty() {
                return Ok(quote! { () });
            }
            if let Some(reason) = translate_ty::unsupported_tuple_arity(items.len()) {
                return Err(Unsupported { reason });
            }
            let elems: Vec<TokenStream> = items
                .iter()
                .map(|t| ref_ty(t, ctx))
                .collect::<Result<_, _>>()?;
            Ok(quote! { crate::baml_bridge::TupleRef<(#(#elems,)*)> })
        }
        Ty::Future(val, throws) => {
            let val_ref = ref_ty(val, ctx)?;
            let throws_ty = match throws.as_ref() {
                Ty::Never => quote! { ::core::convert::Infallible },
                t => ref_throws_ty(t, ctx).unwrap_or_else(|_| quote! { crate::baml_bridge::Value }),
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
                arg_tys.push(ref_ty(&p.ty, ctx)?);
            }
            let args_tuple = if arg_tys.is_empty() {
                quote! { () }
            } else {
                quote! { (#(#arg_tys,)*) }
            };
            let ret_ref = ref_ty(ret, ctx)?;
            let throws_ty = match throws.as_ref() {
                Ty::Never => quote! { ::core::convert::Infallible },
                t => ref_throws_ty(t, ctx).unwrap_or_else(|_| quote! { crate::baml_bridge::Value }),
            };
            Ok(quote! { crate::baml_bridge::FnRef<#args_tuple, #ret_ref, #throws_ty> })
        }
        Ty::Union(items) => {
            let (written, written_null) = unions::strip_null(items);
            let (arms, had_null) = match ctx.unions.flat(items) {
                Some(flat) if written.len() == 1 => (written, flat.nullable),
                Some(flat) => (flat.members.clone(), flat.nullable),
                None => (written, written_null),
            };
            let inner = match arms.as_slice() {
                [] => quote! { () },
                [only] => ref_ty(only, ctx)?,
                arms => {
                    let mut fallback_ambiguous = false;
                    let resolved = if let Some(u) = ctx.unions.lookup(ctx.leaf, items) {
                        Some((ctx.leaf, u))
                    } else {
                        let mut matches = ctx.fallback_leaves.iter().filter_map(|leaf| {
                            ctx.unions.lookup(leaf, items).map(|u| (leaf.as_slice(), u))
                        });
                        match (matches.next(), matches.next()) {
                            (Some(only), None) => Some(only),
                            (Some(_), Some(_)) => {
                                fallback_ambiguous = true;
                                None
                            }
                            (None, _) => None,
                        }
                    };
                    let Some((union_leaf, union_enum)) = resolved else {
                        if fallback_ambiguous {
                            return Err(Unsupported {
                                reason: format!(
                                    "interface method union has distinct synthesized enums in multiple implementor modules: {}",
                                    arms.iter()
                                        .map(std::string::ToString::to_string)
                                        .collect::<Vec<_>>()
                                        .join(" | ")
                                ),
                            });
                        }
                        return Err(Unsupported {
                            reason: format!(
                                "union references a skipped or unknown type: {}",
                                arms.iter()
                                    .map(std::string::ToString::to_string)
                                    .collect::<Vec<_>>()
                                    .join(" | ")
                            ),
                        });
                    };
                    let enum_ident = idents::ident(&union_enum.rust_name);
                    let mods: Vec<_> = union_leaf.iter().map(|seg| idents::ident(seg)).collect();
                    let generics = if union_enum.generic_params.is_empty() {
                        TokenStream::new()
                    } else {
                        let mut args = Vec::new();
                        for param in &union_enum.generic_params {
                            if !ctx.generic_params.iter().any(|scoped| scoped == param) {
                                return Err(Unsupported {
                                    reason: format!(
                                        "union references type variable `{param}` not in scope"
                                    ),
                                });
                            }
                            args.push(idents::ident(param));
                        }
                        quote! { <#(#args),*> }
                    };
                    quote! { crate::#(#mods::)*#enum_ident #generics }
                }
            };
            if had_null && !arms.is_empty() {
                Ok(quote! { ::std::option::Option<#inner> })
            } else {
                Ok(inner)
            }
        }
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } if analysis.is_emitted(&interface.name)
            && matches!(base.as_ref(), Ty::TypeVar(param)
                if ctx.generic_params.iter().any(|p| p == param.as_str())) =>
        {
            let Ty::TypeVar(param) = base.as_ref() else {
                unreachable!("matched a type parameter")
            };
            let param_ident = if param.as_str() == "Self" {
                quote! { Self }
            } else {
                let ident = idents::ident(param.as_str());
                quote! { #ident }
            };
            let member_ident = idents::ident(member.as_str());
            if crate::projections::is_ambiguous(param.as_str(), member.as_str()) {
                let interface = translate_ty::type_path(&interface.name, analysis);
                Ok(quote! { <#param_ident as #interface>::#member_ident })
            } else {
                Ok(quote! { #param_ident::#member_ident })
            }
        }
        Ty::Unknown | Ty::AssociatedTypeProjection { .. } => {
            Ok(quote! { crate::baml_bridge::Value })
        }
        Ty::TypeVar(v) => {
            let name = v.as_str();
            if name == "Self" && ctx.generic_params.iter().any(|p| p == name) {
                return Ok(quote! { Self });
            }
            if ctx.generic_params.iter().any(|p| p == name) {
                let ident = idents::ident(name);
                Ok(quote! { #ident })
            } else {
                Err(Unsupported {
                    reason: format!("type variable `{name}` not in scope"),
                })
            }
        }
        other => translate_ty::translate(other, ctx),
    }
}

/// Translates a `throws` contract to its native Rust type, filtering out open interfaces.
pub(crate) fn ref_throws_ty(ty: &Ty, ctx: &TyCtx<'_>) -> Result<TokenStream, Unsupported> {
    let Some(filtered) = unions::filter_throws_type(ty, ctx.analysis) else {
        return Ok(quote! { ::core::convert::Infallible });
    };
    ref_ty(&filtered, ctx)
}

/// Describes one parameter of a Bridge3 function, method, constructor, or setter.
pub(crate) struct NativeParam {
    /// Parameter declaration: `name: ...`.
    pub(crate) decl: TokenStream,
    /// Optional conversion statement run before the wire closure.
    pub(crate) convert: TokenStream,
    /// Statement encoding this parameter as one flat Format v7 slot (`__w`).
    pub(crate) encode_slot: TokenStream,
}

/// Builds a strictly handle-only [`NativeParam`] for parameter `param` of BAML type `ty`.
///
/// - Strings take `impl AsRef<str>` (inline UTF-8)
/// - Bytes take `impl AsRef<[u8]>` (inline bytes)
/// - `BigInt`s take `impl Borrow<BigInt>` (inline bigint)
/// - Classes / `ListRef` / `MapRef` / `TupleRef` / `FutureRef` take `impl Borrow<T>`
/// - Non-null unions take `impl Into<Union>`
/// - Optionals `T?` take `Option<&str>`, `Option<&[u8]>`, `Option<&BigInt>`,
///   `Option<&T>` (for handle types), or `Option<T>` (for `Copy` scalars / unions),
///   so bare `None` ALWAYS compiles without turbofish!
pub(crate) fn native_param(
    param: &proc_macro2::Ident,
    ty: &Ty,
    ctx: &TyCtx<'_>,
) -> Result<NativeParam, Unsupported> {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::String => Ok(NativeParam {
            decl: quote! { #param: impl ::core::convert::AsRef<::core::primitive::str> },
            convert: TokenStream::new(),
            encode_slot: quote! {
                __w.slot_string(::core::convert::AsRef::<::core::primitive::str>::as_ref(&#param));
            },
        }),
        Ty::Uint8Array => Ok(NativeParam {
            decl: quote! { #param: impl ::core::convert::AsRef<[::core::primitive::u8]> },
            convert: TokenStream::new(),
            encode_slot: quote! {
                __w.slot_bytes(::core::convert::AsRef::<[::core::primitive::u8]>::as_ref(&#param));
            },
        }),
        Ty::Bigint => Ok(NativeParam {
            decl: quote! { #param: impl ::core::borrow::Borrow<crate::baml_bridge::BigInt> },
            convert: TokenStream::new(),
            encode_slot: quote! {
                __w.slot_bigint(::core::borrow::Borrow::<crate::baml_bridge::BigInt>::borrow(&#param));
            },
        }),
        Ty::Literal(lit, ..) => match lit {
            baml_base::Literal::String(_) => {
                let enc = native::encode(ty, &quote! { #param }, ctx);
                Ok(NativeParam {
                    decl: quote! { #param: impl ::core::convert::AsRef<::core::primitive::str> },
                    convert: quote! {
                        let #param = ::core::convert::AsRef::<::core::primitive::str>::as_ref(&#param);
                    },
                    encode_slot: enc,
                })
            }
            baml_base::Literal::Bigint(_) => {
                let enc = native::encode(ty, &quote! { #param }, ctx);
                Ok(NativeParam {
                    decl: quote! { #param: impl ::core::borrow::Borrow<crate::baml_bridge::BigInt> },
                    convert: quote! {
                        let #param = ::core::borrow::Borrow::<crate::baml_bridge::BigInt>::borrow(&#param);
                    },
                    encode_slot: enc,
                })
            }
            _ => {
                let rty = ref_ty(ty, ctx)?;
                let enc = native::encode(ty, &quote! { &#param }, ctx);
                Ok(NativeParam {
                    decl: quote! { #param: #rty },
                    convert: TokenStream::new(),
                    encode_slot: enc,
                })
            }
        },
        Ty::Class(name, _)
            if !native::is_host_callable(name)
                && analysis.crossing(name) != Some(ClassCrossing::HostValue) =>
        {
            let rty = ref_ty(ty, ctx)?;
            Ok(NativeParam {
                decl: quote! { #param: impl ::core::borrow::Borrow<#rty> },
                convert: TokenStream::new(),
                encode_slot: quote! {
                    crate::baml_bridge::codec::Encode::encode(
                        ::core::borrow::Borrow::<#rty>::borrow(&#param),
                        __w,
                    );
                },
            })
        }
        Ty::List(_) | Ty::Map { .. } | Ty::Tuple(_) | Ty::Future(..) => {
            let rty = ref_ty(ty, ctx)?;
            Ok(NativeParam {
                decl: quote! { #param: impl ::core::borrow::Borrow<#rty> },
                convert: TokenStream::new(),
                encode_slot: quote! {
                    crate::baml_bridge::codec::Encode::encode(
                        ::core::borrow::Borrow::<#rty>::borrow(&#param),
                        __w,
                    );
                },
            })
        }
        Ty::Union(items) => {
            let (written, written_null) = unions::strip_null(items);
            let (arms, has_null) = match ctx.unions.flat(items) {
                Some(flat) if written.len() == 1 => (written, flat.nullable),
                Some(flat) => (flat.members.clone(), flat.nullable),
                None => (written, written_null),
            };
            if arms.is_empty() {
                return Ok(NativeParam {
                    decl: quote! { #param: () },
                    convert: TokenStream::new(),
                    encode_slot: quote! { let _ = #param; __w.slot_null(); },
                });
            }
            if arms.len() == 1 {
                if !has_null {
                    return native_param(param, &arms[0], ctx);
                }
                let inner_ty = &arms[0];
                return optional_native_param(param, inner_ty, ctx);
            }
            // Multi-arm union.
            if has_null {
                let inner_rty = ref_union_inner(items, ctx)?;
                return Ok(NativeParam {
                    decl: quote! { #param: ::std::option::Option<#inner_rty> },
                    convert: TokenStream::new(),
                    encode_slot: quote! {
                        match &#param {
                            ::std::option::Option::Some(__v) => {
                                crate::baml_bridge::codec::Encode::encode(__v, __w);
                            }
                            ::std::option::Option::None => __w.slot_null(),
                        }
                    },
                });
            }
            let rty = ref_ty(ty, ctx)?;
            Ok(NativeParam {
                decl: quote! { #param: impl ::std::convert::Into<#rty> },
                convert: quote! { let #param: #rty = ::std::convert::Into::into(#param); },
                encode_slot: quote! { crate::baml_bridge::codec::Encode::encode(&#param, __w); },
            })
        }
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => Ok(NativeParam {
            decl: quote! { #param: impl ::core::borrow::Borrow<crate::baml_bridge::Json> },
            convert: TokenStream::new(),
            encode_slot: quote! {
                crate::baml_bridge::encode_json(
                    ::core::borrow::Borrow::<crate::baml_bridge::Json>::borrow(&#param),
                    __w,
                );
            },
        }),
        _ => {
            let rty = ref_ty(ty, ctx)?;
            let enc = native::encode(ty, &quote! { &#param }, ctx);
            Ok(NativeParam {
                decl: quote! { #param: #rty },
                convert: TokenStream::new(),
                encode_slot: enc,
            })
        }
    }
}

/// Resolves the non-null Rust enum path for a multi-arm `Ty::Union(items)` using
/// the original written `items` slice (which `UnionRegistry::lookup` is keyed by).
fn ref_union_inner(items: &[Ty], ctx: &TyCtx<'_>) -> Result<TokenStream, Unsupported> {
    let resolved = if let Some(u) = ctx.unions.lookup(ctx.leaf, items) {
        Some((ctx.leaf, u))
    } else {
        let mut matches = ctx
            .fallback_leaves
            .iter()
            .filter_map(|leaf| ctx.unions.lookup(leaf, items).map(|u| (leaf.as_slice(), u)));
        match (matches.next(), matches.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        }
    };
    let Some((union_leaf, union_enum)) = resolved else {
        return Err(Unsupported {
            reason: format!(
                "union references a skipped or unknown type: {}",
                items
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
        });
    };
    let enum_ident = idents::ident(&union_enum.rust_name);
    let mods: Vec<_> = union_leaf.iter().map(|seg| idents::ident(seg)).collect();
    let generics = if union_enum.generic_params.is_empty() {
        TokenStream::new()
    } else {
        let mut args = Vec::new();
        for param in &union_enum.generic_params {
            if !ctx.generic_params.iter().any(|scoped| scoped == param) {
                return Err(Unsupported {
                    reason: format!("union references type variable `{param}` not in scope"),
                });
            }
            args.push(idents::ident(param));
        }
        quote! { <#(#args),*> }
    };
    Ok(quote! { crate::#(#mods::)*#enum_ident #generics })
}

/// Optional parameter `T?` typed so bare `None` compiles without turbofish.
fn optional_native_param(
    param: &proc_macro2::Ident,
    inner_ty: &Ty,
    ctx: &TyCtx<'_>,
) -> Result<NativeParam, Unsupported> {
    let analysis = ctx.analysis;
    match resolve(inner_ty, analysis) {
        Ty::String => Ok(NativeParam {
            decl: quote! { #param: ::std::option::Option<&::core::primitive::str> },
            convert: TokenStream::new(),
            encode_slot: quote! {
                match #param {
                    ::std::option::Option::Some(__v) => __w.slot_string(__v),
                    ::std::option::Option::None => __w.slot_null(),
                }
            },
        }),
        Ty::Uint8Array => Ok(NativeParam {
            decl: quote! { #param: ::std::option::Option<&[::core::primitive::u8]> },
            convert: TokenStream::new(),
            encode_slot: quote! {
                match #param {
                    ::std::option::Option::Some(__v) => __w.slot_bytes(__v),
                    ::std::option::Option::None => __w.slot_null(),
                }
            },
        }),
        Ty::Bigint => Ok(NativeParam {
            decl: quote! { #param: ::std::option::Option<&crate::baml_bridge::BigInt> },
            convert: TokenStream::new(),
            encode_slot: quote! {
                match #param {
                    ::std::option::Option::Some(__v) => __w.slot_bigint(__v),
                    ::std::option::Option::None => __w.slot_null(),
                }
            },
        }),
        Ty::Class(name, _)
            if !native::is_host_callable(name)
                && analysis.crossing(name) != Some(ClassCrossing::HostValue) =>
        {
            let inner_rty = ref_ty(inner_ty, ctx)?;
            Ok(NativeParam {
                decl: quote! { #param: ::std::option::Option<&#inner_rty> },
                convert: TokenStream::new(),
                encode_slot: quote! {
                    match #param {
                        ::std::option::Option::Some(__v) => {
                            crate::baml_bridge::codec::Encode::encode(__v, __w);
                        }
                        ::std::option::Option::None => __w.slot_null(),
                    }
                },
            })
        }
        Ty::List(_) | Ty::Map { .. } | Ty::Tuple(_) | Ty::Future(..) => {
            let inner_rty = ref_ty(inner_ty, ctx)?;
            Ok(NativeParam {
                decl: quote! { #param: ::std::option::Option<&#inner_rty> },
                convert: TokenStream::new(),
                encode_slot: quote! {
                    match #param {
                        ::std::option::Option::Some(__v) => {
                            crate::baml_bridge::codec::Encode::encode(__v, __w);
                        }
                        ::std::option::Option::None => __w.slot_null(),
                    }
                },
            })
        }
        _ => {
            let inner_rty = ref_ty(inner_ty, ctx)?;
            let inner_enc = native::encode(inner_ty, &quote! { __v }, ctx);
            Ok(NativeParam {
                decl: quote! { #param: ::std::option::Option<#inner_rty> },
                convert: TokenStream::new(),
                encode_slot: quote! {
                    match &#param {
                        ::std::option::Option::Some(__v) => { #inner_enc }
                        ::std::option::Option::None => __w.slot_null(),
                    }
                },
            })
        }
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

/// Whether `ty`'s native Rust type implements `Eq` and `Hash`.
pub(crate) fn ref_ty_is_eq_hash(ty: &Ty, ctx: &TyCtx<'_>) -> bool {
    let analysis = ctx.analysis;
    match resolve(ty, analysis) {
        Ty::Float | Ty::Unknown | Ty::Literal(baml_base::Literal::Float(_), ..) => false,
        Ty::TypeAlias(n) if translate_ty::is_canonical_json(n) => false,
        Ty::Class(name, _) => {
            !native::is_host_callable(name)
                && analysis.crossing(name) != Some(ClassCrossing::HostValue)
        }
        Ty::TypeVar(_) | Ty::AssociatedTypeProjection { .. } => false,
        Ty::Union(items) => {
            let (arms, _) = unions::strip_null(items);
            arms.iter().all(|a| ref_ty_is_eq_hash(a, ctx))
        }
        _ => true,
    }
}

/// Emits the single handle-backed Rust struct for a `ClassCrossing::Fields`
/// class on `Backend::Native`:
/// `pub struct Person(crate::baml_bridge::ObjectHandle);`
/// with constructor `new(...)`, field getters/setters (`clear_*` for optionals),
/// `downgrade`, `repr`, cycle-safe `Debug`, BAML methods, and all flat Format v7
/// codec impls.
pub(crate) fn emit_class_handle(
    name: &Name,
    class: &Class,
    properties: &[ClassProperty],
    field_ctx: &TyCtx<'_>,
    class_params: &[String],
    method_tokens: &[TokenStream],
) -> Result<TokenStream, SkipWarning> {
    let analysis = field_ctx.analysis;
    let class_name = analysis.names.type_name(name);
    let ident = idents::ident(class_name);
    let qualified = library_name(name);
    let sdk_type_idx = analysis.native.type_index_of(name);
    let field_count = properties.len();
    let docs = crate::emit::function::doc_attrs(class.docstring.as_deref());

    let param_idents: Vec<proc_macro2::Ident> =
        class_params.iter().map(|p| idents::ident(p)).collect();
    let is_generic = !param_idents.is_empty();
    let (bounded_generics, type_generics, type_args_json, realized_type_args) = if is_generic {
        let bounded = param_idents
            .iter()
            .map(|id| quote! { #id: crate::baml_bridge::BamlValue });
        let args = param_idents
            .iter()
            .map(|id| quote! { <#id as crate::baml_bridge::codec::BamlType>::baml_type() });
        let r_args: Vec<TokenStream> = param_idents
            .iter()
            .map(
                |id| quote! { <#id as crate::baml_bridge::codec::BamlType>::realized_ty(__linked) },
            )
            .collect();
        (
            quote! { <#(#bounded),*> },
            quote! { <#(#param_idents),*> },
            quote! { ::std::vec![#(#args),*] },
            r_args,
        )
    } else {
        (
            TokenStream::new(),
            TokenStream::new(),
            quote! { ::std::vec![] },
            Vec::new(),
        )
    };

    let mut used_methods: HashSet<String> = HashSet::new();
    for m in class.static_methods.iter().chain(&class.instance_methods) {
        if m.name.as_str().contains('$') {
            continue;
        }
        let cid = crate::names::CallableId::Method {
            class: name.clone(),
            method: m.name.clone(),
        };
        if let Some(d) = analysis
            .names
            .binding_if_any(&cid, crate::names::Binding::Direct)
        {
            used_methods.insert(d.to_string());
        }
        if let Some(d) = analysis
            .names
            .binding_if_any(&cid, crate::names::Binding::DirectWithOptions)
        {
            used_methods.insert(d.to_string());
        }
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
    let downgrade_ident = alloc_unique("downgrade");
    let repr_ident = alloc_unique("repr");

    let ctor_param_names = analysis
        .names
        .allocate_params(properties.iter().map(|p| &p.name));

    // A parameter named like a field starting with an uppercase ASCII letter
    // (`Some`, `Ok`, `Self_`) can collide with a unit variant of its enum type
    // in a pattern binding (E0170): lowercase it uniquely, matching `emit/class.rs`.
    let mut taken_ctor_params: HashSet<String> = ctor_param_names
        .values()
        .map(|s| idents::ident(s).to_string())
        .collect();
    let mut new_params = Vec::new();
    let mut new_converts = Vec::new();
    let mut new_encodes = Vec::new();
    let mut getters_setters = Vec::new();

    for (field_idx, prop) in properties.iter().enumerate() {
        let field_idx_u32 = u32::try_from(field_idx).unwrap_or(u32::MAX);
        let field_str = analysis.names.field(name, &prop.name);
        let raw_param = &ctor_param_names[&prop.name];
        let mut param_ident = idents::ident(raw_param);
        {
            let text = param_ident.to_string();
            let bare = text.trim_start_matches("r#");
            let collides_with_variant = matches!(bare, "Some" | "None" | "Ok" | "Err")
                || match resolve(&prop.ty, analysis) {
                    Ty::Enum(ename) | Ty::EnumVariant(ename, _) => {
                        analysis.native.enum_variants(ename).iter().any(|v| {
                            idents::ident(analysis.names.variant(ename, &baml_base::Name::new(v)))
                                == param_ident
                        })
                    }
                    _ => false,
                };
            if collides_with_variant {
                let mut lower = bare.to_lowercase();
                loop {
                    let candidate = idents::ident(&lower);
                    if taken_ctor_params.insert(candidate.to_string()) {
                        param_ident = candidate;
                        break;
                    }
                    lower.push('_');
                }
            }
        }
        let safe_param = if param_ident.to_string().starts_with("__") {
            format_ident!("__baml_field_{field_idx}")
        } else {
            param_ident.clone()
        };

        let mp = native_param(&safe_param, &prop.ty, field_ctx).map_err(|u| {
            SkipWarning::new(
                name,
                format!(
                    "generator bug: analysis accepted field `{}` but native param failed: {}",
                    prop.name, u.reason
                ),
            )
        })?;
        if safe_param != param_ident {
            let decl_str = mp.decl.to_string();
            let rhs: TokenStream = decl_str
                .split_once(':')
                .map(|(_, rhs)| rhs)
                .unwrap_or("()")
                .parse()
                .unwrap_or_default();
            new_params.push(quote! { #param_ident: #rhs });
            new_converts.push(quote! { let #safe_param = #param_ident; });
        } else {
            new_params.push(mp.decl);
        }
        if !mp.convert.is_empty() {
            new_converts.push(mp.convert);
        }
        new_encodes.push(mp.encode_slot);

        // Getter: `pub fn <field>(&self) -> Result<RefTy, Error>`
        let field_ty = ref_ty(&prop.ty, field_ctx).map_err(|u| {
            SkipWarning::new(
                name,
                format!(
                    "generator bug: analysis accepted field `{}` but translation failed: {}",
                    prop.name, u.reason
                ),
            )
        })?;
        let getter_ident = alloc_unique(field_str);
        let decode_expr = decode_ref_expr(&prop.ty, field_ctx);
        let field_docs = crate::emit::function::doc_attrs(prop.docstring.as_deref());
        getters_setters.push(quote! {
            #(#field_docs)*
            pub fn #getter_ident(&self) -> ::std::result::Result<#field_ty, crate::baml_bridge::Error> {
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

        // Setter: `set_<field>(val)` without Option wrapper + `clear_<field>()` for optionals.
        let raw_stem = field_str.trim_start_matches("r#");
        let setter_ident = alloc_unique(&format!("set_{raw_stem}"));
        let resolved_prop = resolve(&prop.ty, analysis);
        #[allow(clippy::items_after_statements)]
        enum OptionalSetterKind {
            SingleArm(Ty),
            MultiArmUnion(TokenStream),
        }
        let optional_setter = match resolved_prop {
            Ty::Union(items) => {
                let (written, written_null) = unions::strip_null(items);
                let (arms, has_null) = match field_ctx.unions.flat(items) {
                    Some(flat) if written.len() == 1 => (written, flat.nullable),
                    Some(flat) => (flat.members.clone(), flat.nullable),
                    None => (written, written_null),
                };
                if has_null && !arms.is_empty() {
                    if arms.len() == 1 {
                        Some(OptionalSetterKind::SingleArm(arms[0].clone()))
                    } else {
                        ref_union_inner(items, field_ctx)
                            .ok()
                            .map(OptionalSetterKind::MultiArmUnion)
                    }
                } else {
                    None
                }
            }
            _ => None,
        };
        let val_ident = format_ident!("value");
        if let Some(opt_kind) = optional_setter {
            let clear_ident = alloc_unique(&format!("clear_{raw_stem}"));
            let setter_param = match opt_kind {
                OptionalSetterKind::SingleArm(inner_ty) => {
                    native_param(&val_ident, &inner_ty, field_ctx).ok()
                }
                OptionalSetterKind::MultiArmUnion(inner_rty) => Some(NativeParam {
                    decl: quote! { #val_ident: impl ::std::convert::Into<#inner_rty> },
                    convert: quote! { let #val_ident: #inner_rty = ::std::convert::Into::into(#val_ident); },
                    encode_slot: quote! { crate::baml_bridge::codec::Encode::encode(&#val_ident, __w); },
                }),
            };
            if let Some(mp) = setter_param {
                let decl = mp.decl;
                let conv = mp.convert;
                let enc = mp.encode_slot;
                getters_setters.push(quote! {
                    pub fn #setter_ident(&self, #decl) -> ::std::result::Result<(), crate::baml_bridge::Error> {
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
        } else if let Ok(mp) = native_param(&val_ident, &prop.ty, field_ctx) {
            let decl = mp.decl;
            let conv = mp.convert;
            let enc = mp.encode_slot;
            getters_setters.push(quote! {
                pub fn #setter_ident(&self, #decl) -> ::std::result::Result<(), crate::baml_bridge::Error> {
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

    let hash_param_ident = {
        let mut candidate = "__H".to_string();
        let mut suffix = 0usize;
        while param_idents.iter().any(|p| *p == candidate) {
            candidate = format!("__H{suffix}");
            suffix += 1;
        }
        idents::ident(&candidate)
    };

    let (struct_def, std_impls, wrap_handle, alloc_stmt) = if is_generic {
        (
            quote! {
                #(#docs)*
                pub struct #ident #bounded_generics(
                    crate::baml_bridge::ObjectHandle,
                    ::std::marker::PhantomData<fn() -> (#(#param_idents,)*)>,
                );
            },
            quote! {
                impl #bounded_generics ::std::clone::Clone for #ident #type_generics {
                    fn clone(&self) -> Self {
                        Self(::std::clone::Clone::clone(&self.0), ::std::marker::PhantomData)
                    }
                }
                impl #bounded_generics ::std::cmp::PartialEq for #ident #type_generics {
                    fn eq(&self, other: &Self) -> ::core::primitive::bool {
                        self.0 == other.0
                    }
                }
                impl #bounded_generics ::std::cmp::Eq for #ident #type_generics {}
                impl #bounded_generics ::std::hash::Hash for #ident #type_generics {
                    fn hash<#hash_param_ident: ::std::hash::Hasher>(&self, state: &mut #hash_param_ident) {
                        ::std::hash::Hash::hash(&self.0, state);
                    }
                }
            },
            quote! { Self(__handle, ::std::marker::PhantomData) },
            quote! {
                let __tj = <Self as crate::baml_bridge::codec::BamlType>::baml_type().to_string();
                let __handle = crate::baml_bridge::ObjectHandle::alloc_typed(__linked, &__tj, |__w| {
                    __w.count(#field_count);
                    #(#new_encodes)*
                })?;
            },
        )
    } else {
        (
            quote! {
                #(#docs)*
                #[derive(Clone, PartialEq, Eq, Hash)]
                pub struct #ident(crate::baml_bridge::ObjectHandle);
            },
            TokenStream::new(),
            quote! { Self(__handle) },
            quote! {
                let __type_id = __linked.type_id(#sdk_type_idx).ok_or_else(|| {
                    crate::baml_bridge::Error::Sdk(crate::baml_bridge::SdkError::new(
                        ::std::format!("library does not list `{}`", #qualified)
                    ))
                })?;
                let __handle = crate::baml_bridge::ObjectHandle::alloc(__linked, __type_id, |__w| {
                    __w.count(#field_count);
                    #(#new_encodes)*
                })?;
            },
        )
    };

    let decode_handle_call = if is_generic {
        quote! {
            crate::baml_bridge::handles::read_typed_ref_instance::<Self>(
                __r,
                #sdk_type_idx,
                #qualified,
            )?
        }
    } else {
        quote! {
            crate::baml_bridge::handles::read_ref_instance_dynamic(
                __r,
                #sdk_type_idx,
                #qualified,
            )?
        }
    };

    let new_doc = format!("Allocates a new live `{class_name}` instance on `bex2_heap`.");
    let downgrade_doc = format!("Creates a non-rooting weak handle to this `{class_name}`.");

    Ok(quote! {
        #struct_def
        #std_impls

        impl #bounded_generics #ident #type_generics {
            #[doc = #new_doc]
            #new_too_many
            pub fn #ctor_ident(#(#new_params),*) -> ::std::result::Result<Self, crate::baml_bridge::Error> {
                #(#new_converts)*
                let __lib = crate::_native::library().map_err(crate::baml_bridge::Error::Sdk)?;
                let __linked = __lib.linked();
                __linked.check_sdk_type_ok(#sdk_type_idx)?;
                #alloc_stmt
                ::std::result::Result::Ok(#wrap_handle)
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

            #(#method_tokens)*
        }

        impl #bounded_generics ::std::fmt::Debug for #ident #type_generics {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Debug::fmt(&self.0, f)
            }
        }

        impl #bounded_generics crate::baml_bridge::RefObject for #ident #type_generics {
            fn object_handle(&self) -> &crate::baml_bridge::ObjectHandle {
                &self.0
            }
            fn from_object_handle(
                __handle: crate::baml_bridge::ObjectHandle,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                ::std::result::Result::Ok(#wrap_handle)
            }
            fn expected_handle_kind() -> ::core::primitive::u8 {
                crate::baml_bridge::handle_kind::INSTANCE
            }
            fn expected_type_name() -> ::std::option::Option<&'static ::core::primitive::str> {
                ::std::option::Option::Some(#qualified)
            }
        }

        impl #bounded_generics crate::baml_bridge::codec::BamlType for #ident #type_generics {
            fn baml_type() -> crate::baml_bridge::serde_json::Value {
                crate::baml_bridge::named_type("class", #qualified, #type_args_json)
            }

            fn realized_ty(
                __linked: &crate::baml_bridge::Linked,
            ) -> crate::baml_bridge::RealizedTy {
                crate::baml_bridge::RealizedTy::Class(
                    __linked.wire_head(#sdk_type_idx),
                    ::std::boxed::Box::new([#(#realized_type_args),*]),
                )
            }
        }

        impl #bounded_generics crate::baml_bridge::codec::Encode for #ident #type_generics {
            fn encode(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.slot_handle(self.0.handle());
            }
        }

        impl #bounded_generics crate::baml_bridge::codec::Decode for #ident #type_generics {
            fn decode(
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let __handle = #decode_handle_call;
                ::std::result::Result::Ok(#wrap_handle)
            }
        }

        impl #bounded_generics crate::baml_bridge::codec::EncodeDynamic for #ident #type_generics {
            fn encode_dynamic(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                __w.slot_handle(self.0.handle());
            }
        }

        impl #bounded_generics crate::baml_bridge::codec::FromDynamic for #ident #type_generics {
            fn from_dynamic(
                __r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<::std::option::Option<Self>, crate::baml_bridge::DecodeError> {
                let __pos = __r.position();
                if __r.u8()? == crate::baml_bridge::tag::REF_HANDLE {
                    let __id_pos = __r.position();
                    let __id = __r.u64()?;
                    let __kind = __r.u8()?;
                    let __rtid = __r.u32()?;
                    if __kind == crate::baml_bridge::handle_kind::INSTANCE {
                        let __actual = __r.resolve_handle_ty(__id, __rtid)?;
                        if <Self as crate::baml_bridge::codec::BamlType>::matches_handle_ty(
                            __r.linked(),
                            &__actual,
                        ) {
                            __r.linked().check_sdk_type_ok(#sdk_type_idx)?;
                            __r.linked().check_realized_ty_ok(&__actual)?;
                            let __raw = __r.adopt_handle(__id_pos, __id)?;
                            let __handle = crate::baml_bridge::ObjectHandle::from_parts(
                                __raw,
                                __r.linked_arc(),
                            );
                            return ::std::result::Result::Ok(::std::option::Option::Some(
                                #wrap_handle,
                            ));
                        }
                    }
                }
                __r.seek(__pos);
                ::std::result::Result::Ok(::std::option::Option::None)
            }

            fn from_resolved_handle(
                __linked: ::std::sync::Arc<crate::baml_bridge::Linked>,
                __raw: crate::baml_bridge::Handle,
                _kind: ::core::primitive::u8,
                _rtid: ::core::primitive::u32,
                __actual: ::std::sync::Arc<crate::baml_bridge::RealizedTy>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                __linked.check_sdk_type_ok(#sdk_type_idx)?;
                __linked.check_realized_ty_ok(&__actual)?;
                let __handle = crate::baml_bridge::ObjectHandle::from_parts(__raw, __linked);
                ::std::result::Result::Ok(#wrap_handle)
            }
        }
    })
}

/// Emits an expression decoding one flat Format v7 slot into `ref_ty(ty)` from `__r`.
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
        Ty::EnumVariant(name, variant) => {
            let path = translate_ty::type_path(name, analysis);
            let variant_ident = idents::ident(analysis.names.variant(name, variant));
            let expected = format!("{}.{variant}", library_name(name));
            quote! {{
                let __v: #path = crate::baml_bridge::codec::Decode::decode(__r)?;
                if __v != #path::#variant_ident {
                    return ::std::result::Result::Err(crate::baml_bridge::DecodeError::WrongType {
                        expected: #expected,
                        got: "another variant",
                    });
                }
                ::std::result::Result::Ok(__v)
            }}
        }
        Ty::Never => quote! {
            ::core::result::Result::<::core::convert::Infallible, crate::baml_bridge::DecodeError>::Err(
                crate::baml_bridge::DecodeError::WrongType {
                    expected: "never",
                    got: "a return value",
                },
            )
        },
        Ty::TypeAlias(name) if translate_ty::is_canonical_json(name) => {
            quote! { crate::baml_bridge::decode_json(__r) }
        }
        _ => {
            if let Ok(rty) = ref_ty(ty, ctx) {
                quote! { <#rty as crate::baml_bridge::codec::Decode>::decode(__r) }
            } else {
                quote! { crate::baml_bridge::codec::Decode::decode(__r) }
            }
        }
    }
}

/// Emits `DecodeMapKey` for a generated native enum.
pub(crate) fn emit_enum_ref_impls(name: &Name, _enum_: &Enum, analysis: &Analysis) -> TokenStream {
    let ident = idents::ident(analysis.names.type_name(name));
    quote! {
        impl crate::baml_bridge::DecodeMapKey for #ident {
            fn decode_map_key(
                r: &mut crate::baml_bridge::Reader<'_>,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                <Self as crate::baml_bridge::codec::Decode>::decode(r)
            }
        }
    }
}

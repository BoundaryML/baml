//! Synthesized union-enum emission: one variant per (null-stripped) arm,
//! `From` per concrete payload arm so call sites can pass bare arm values
//! through the generated `impl Into<_>` parameters.
//!
//! A union with a `TypeVar` arm (`T | string`) becomes a *generic* enum
//! (`TOrString<T>`). The `TypeVar` arm gets no `From` impl: a blanket
//! `impl<T> From<T>` would overlap every concrete arm's `From` (they
//! coincide when `T` is instantiated to that arm's type), which Rust's
//! coherence rejects — so those arms are constructed by variant.

use baml_sdkgen_types::Ty;
use proc_macro2::TokenStream;
use quote::quote;

use crate::{
    SkipWarning, idents,
    translate_ty::TyCtx,
    unions::{Conversion, UnionArmKind, UnionEnum},
};

/// Emit the enum + `From` impls + conversions for one synthesized union.
///
/// A translation failure here means the registry and the translator
/// disagree on the supported subset — a generator bug; the caller
/// escalates rather than skipping.
pub(crate) fn emit(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> Result<TokenStream, SkipWarning> {
    let ident = idents::ident(&union_enum.rust_name);
    let param_idents: Vec<_> = union_enum
        .generic_params
        .iter()
        .map(|p| idents::ident(p))
        .collect();
    let is_generic = !param_idents.is_empty();
    let (bounded_generics, type_generics) = if param_idents.is_empty() {
        (TokenStream::new(), TokenStream::new())
    } else {
        let bounded = param_idents
            .iter()
            .map(|id| quote! { #id: crate::baml_bridge::BamlThrows });
        (quote! { <#(#bounded),*> }, quote! { <#(#param_idents),*> })
    };

    let has_host_callable = union_enum.arms.iter().any(|arm| match &arm.kind {
        UnionArmKind::Payload(ty) => matches!(
            crate::bridge3::resolve(ty, ctx.analysis),
            Ty::Class(n, _) if crate::native::is_host_callable(n)
        ),
        UnionArmKind::Literal(_) => false,
    });
    let all_eq_hash = !is_generic
        && !has_host_callable
        && union_enum.arms.iter().all(|arm| match &arm.kind {
            UnionArmKind::Payload(ty) => crate::bridge3::ref_ty_is_eq_hash(ty, ctx),
            UnionArmKind::Literal(lit) => !matches!(lit, baml_base::Literal::Float(_)),
        });
    let derives = if has_host_callable {
        quote! { #[derive(Debug)] }
    } else if all_eq_hash {
        quote! { #[derive(Debug, Clone, PartialEq, Eq, Hash)] }
    } else {
        quote! { #[derive(Debug, Clone, PartialEq)] }
    };

    let mut variant_defs = Vec::new();
    let mut from_impls = Vec::new();
    let mut slot_impls = Vec::new();
    let mut seen_from: std::collections::HashSet<String> = std::collections::HashSet::new();

    if !is_generic && !has_host_callable {
        seen_from.insert(format!("&{ident}"));
        from_impls.push(quote! {
            impl ::std::convert::From<&#ident> for #ident {
                fn from(value: &#ident) -> Self {
                    ::std::clone::Clone::clone(value)
                }
            }
        });
    }

    for arm in &union_enum.arms {
        let variant = idents::ident(&arm.variant);
        match &arm.kind {
            UnionArmKind::Payload(ty) => {
                let payload = crate::bridge3::ref_ty(ty, ctx).map_err(|u| SkipWarning {
                    fqn: union_enum.rust_name.clone(),
                    local: true,
                    reason: format!(
                        "generator bug: registered union arm failed to translate: {}",
                        u.reason
                    ),
                })?;
                variant_defs.push(quote! { #variant(#payload) });

                let is_hc = matches!(
                    crate::bridge3::resolve(ty, ctx.analysis),
                    Ty::Class(n, _) if crate::native::is_host_callable(n)
                );
                if !matches!(ty, Ty::TypeVar(..)) {
                    let key = payload.to_string();
                    if seen_from.insert(key.clone()) {
                        from_impls.push(quote! {
                            impl #bounded_generics ::std::convert::From<#payload>
                                for #ident #type_generics
                            {
                                fn from(value: #payload) -> Self {
                                    Self::#variant(value)
                                }
                            }
                        });
                        if !is_generic && !is_hc {
                            let enc = crate::native::encode(ty, &quote! { self }, ctx);
                            slot_impls.push(quote! {
                                impl crate::baml_bridge::SlotInput<#ident> for #payload {
                                    fn encode_slot(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                                        #enc
                                    }
                                }
                            });
                        }
                    }
                    let ref_key = format!("&{key}");
                    if !is_hc && seen_from.insert(ref_key) {
                        from_impls.push(quote! {
                            #[allow(clippy::clone_on_copy)]
                            impl #bounded_generics ::std::convert::From<&#payload>
                                for #ident #type_generics
                            {
                                fn from(value: &#payload) -> Self {
                                    Self::#variant(::std::clone::Clone::clone(value))
                                }
                            }
                        });
                        if !is_generic {
                            let enc = crate::native::encode(ty, &quote! { *self }, ctx);
                            slot_impls.push(quote! {
                                #[allow(clippy::explicit_auto_deref)]
                                impl crate::baml_bridge::SlotInput<#ident> for &#payload {
                                    fn encode_slot(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                                        #enc
                                    }
                                }
                            });
                        }
                    }
                    match crate::bridge3::resolve(ty, ctx.analysis) {
                        Ty::String if seen_from.insert("&str".to_string()) => {
                            from_impls.push(quote! {
                                impl #bounded_generics ::std::convert::From<&::core::primitive::str>
                                    for #ident #type_generics
                                {
                                    fn from(value: &::core::primitive::str) -> Self {
                                        Self::#variant(::std::string::String::from(value))
                                    }
                                }
                            });
                            if !is_generic {
                                slot_impls.push(quote! {
                                    impl crate::baml_bridge::SlotInput<#ident> for &::core::primitive::str {
                                        fn encode_slot(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                                            __w.slot_string(self);
                                        }
                                    }
                                });
                            }
                        }
                        Ty::Uint8Array if seen_from.insert("&[u8]".to_string()) => {
                            from_impls.push(quote! {
                                impl #bounded_generics ::std::convert::From<&[::core::primitive::u8]>
                                    for #ident #type_generics
                                {
                                    fn from(value: &[::core::primitive::u8]) -> Self {
                                        Self::#variant(value.to_vec())
                                    }
                                }
                            });
                            if !is_generic {
                                slot_impls.push(quote! {
                                    impl crate::baml_bridge::SlotInput<#ident> for &[::core::primitive::u8] {
                                        fn encode_slot(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                                            __w.slot_bytes(self);
                                        }
                                    }
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            UnionArmKind::Literal(_) => {
                variant_defs.push(quote! { #variant });
            }
        }
    }

    let conversions = crate::native::union_impls(union_enum, ctx);

    Ok(quote! {
        #derives
        pub enum #ident #bounded_generics {
            #(#variant_defs,)*
        }

        #(#from_impls)*

        #(#slot_impls)*

        #conversions
    })
}

/// `From` an alias's union into a wider union it was spliced into: each
/// member to the same member of the wider union. `None` for a generic
/// union (its members depend on the instantiation).
pub(crate) fn conversion(conversion: &Conversion<'_>) -> Option<TokenStream> {
    let (from, into) = (conversion.from, conversion.into);
    if !from.generic_params.is_empty() || !into.generic_params.is_empty() {
        return None;
    }
    let mods = conversion
        .from_leaf
        .iter()
        .map(|segment| idents::ident(segment));
    let from_ident = idents::ident(&from.rust_name);
    let from_path = quote! { crate::#(#mods::)*#from_ident };
    let into_ident = idents::ident(&into.rust_name);
    let mut arms = Vec::new();
    for arm in &from.arms {
        let target = into
            .arms
            .iter()
            .find(|wide| wide.canonical == arm.canonical)?;
        let (variant, wide) = (idents::ident(&arm.variant), idents::ident(&target.variant));
        arms.push(match arm.kind {
            UnionArmKind::Payload(_) => {
                quote! { #from_path::#variant(__value) => Self::#wide(__value) }
            }
            UnionArmKind::Literal(_) => quote! { #from_path::#variant => Self::#wide },
        });
    }
    Some(quote! {
        impl ::std::convert::From<#from_path> for #into_ident {
            fn from(value: #from_path) -> Self {
                match value {
                    #(#arms,)*
                }
            }
        }
    })
}

//! Synthesized union-enum emission: one variant per (null-stripped) arm,
//! `From` per concrete payload arm so call sites can pass bare arm values
//! through the generated `impl Into<_>` parameters, and trial-order decode.
//!
//! A union with a `TypeVar` arm (`T | string`) becomes a *generic* enum
//! (`TOrString<T>`). The `TypeVar` arm gets no `From` impl: a blanket
//! `impl<T> From<T>` would overlap every concrete arm's `From` (they
//! coincide when `T` is instantiated to that arm's type), which Rust's
//! coherence rejects — so those arms are constructed by variant.
//!
//! The impl shape is pinned by the hand-written executable spec in
//! `bridge_rust/tests/conversions.rs`.
//!
//! Under the `serde` feature a union is untagged, as in BAML's own JSON: an
//! arm serializes as its payload (a literal arm as its string), and
//! deserializing takes the first arm, in declaration order, that the value
//! fits. A union with a `@json.fallback` arm picks by tag instead, with the
//! tree in [`baml_type::json_tags`]: reaching an arm is final, and the
//! fallback takes a tag value no arm has. The impls are
//! written out rather than derived with
//! `#[serde(untagged)]`: serde's untagged buffer cannot read a float while
//! `serde_json`'s `arbitrary_precision` feature is on, and `baml_bridge`
//! turns it on. Values are buffered as a `serde_json::Value` (the bridge's
//! re-exported `serde_json`) instead, and each arm reads an owned copy, so
//! a type parameter needs only the `Deserialize<'de>` bound serde's derive
//! puts on an enclosing class.

use baml_sdkgen_types::{
    Ty,
    json_tags::{TagTree, tag_tree},
};
use proc_macro2::TokenStream;
use quote::quote;

use crate::{
    SkipWarning, idents,
    translate_ty::{self, TyCtx},
    unions::{Conversion, UnionArmKind, UnionEnum},
    wire_ty,
};

/// Emit the enum + `From` impls + conversions for one synthesized union.
///
/// A translation failure here means the registry and the translator
/// disagree on the supported subset — a generator bug; the caller
/// escalates rather than skipping.
pub(crate) fn emit(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> Result<TokenStream, SkipWarning> {
    let native_backend = ctx.analysis.backend == crate::Backend::Native;
    if native_backend {
        return emit_native(union_enum, ctx);
    }

    let ident = idents::ident(&union_enum.rust_name);

    // `<T: BamlValue, …>` on the enum + impl headers, `<T, …>` on the
    // referenced type. Empty for a fully concrete union.
    let param_idents: Vec<_> = union_enum
        .generic_params
        .iter()
        .map(|p| idents::ident(p))
        .collect();
    let (bounded_generics, type_generics) = if param_idents.is_empty() {
        (TokenStream::new(), TokenStream::new())
    } else {
        // Native: a union generic over a callback's error type only reads
        // it back (`BamlThrows`); its codecs ask for `BamlValue` themselves.
        let bound = if ctx.analysis.backend == crate::Backend::Native {
            quote! { crate::baml_bridge::BamlThrows }
        } else {
            quote! { crate::baml_bridge::BamlValue }
        };
        let bounded = param_idents.iter().map(|id| quote! { #id: #bound });
        (quote! { <#(#bounded),*> }, quote! { <#(#param_idents),*> })
    };

    let mut variant_defs = Vec::new();
    let mut from_impls = Vec::new();
    let mut encode_arms = Vec::new();
    let mut throw_arms = Vec::new();
    let mut trial_decodes = Vec::new();
    let mut indexed_decodes = Vec::new();
    let mut baml_ty_options = Vec::new();
    let mut serialize_arms = Vec::new();
    let mut deserialize_trials = Vec::new();
    // Each class an arm can be, with the arm's read: the tree below chooses
    // among them, and a class behind an alias reads as its arm.
    let mut tagged_arms: Vec<(Vec<(String, baml_base::Literal)>, TokenStream)> = Vec::new();
    let mut fallback_arm = None;
    let name_str = union_enum.rust_name.as_str();
    let arity = union_enum.arms.len();
    // Each arm is the exact type it declares, a type variable arm spelled as
    // the Rust type the enum is instantiated with.
    let own_type_var = wire_ty::own_type_var(&union_enum.generic_params);
    for (index, arm) in union_enum.arms.iter().enumerate() {
        let variant = idents::ident(&arm.variant);
        match &arm.kind {
            UnionArmKind::Payload(ty) => {
                let payload = translate_ty::translate(ty, ctx).map_err(|u| SkipWarning {
                    fqn: union_enum.rust_name.clone(),
                    // A synthesized union has no package of its own, and a
                    // generator bug is always worth listing.
                    local: true,
                    reason: format!(
                        "generator bug: registered union arm failed to translate: {}",
                        u.reason
                    ),
                })?;
                let arm_ty = if ctx.analysis.backend == crate::Backend::Native {
                    // The native back end writes no bridge type descriptors.
                    Ok(TokenStream::new())
                } else {
                    wire_ty::wire_ty(ty, ctx, &own_type_var)
                }
                .map_err(|u| SkipWarning {
                    fqn: union_enum.rust_name.clone(),
                    local: true,
                    reason: format!(
                        "generator bug: registered union arm has no wire spelling: {}",
                        u.reason
                    ),
                })?;
                baml_ty_options.push(arm_ty.clone());
                variant_defs.push(quote! { #variant(#payload) });
                // A `TypeVar` arm gets no `From` (coherence — see the module
                // docs); it is constructed by naming the variant.
                if !matches!(ty, Ty::TypeVar(..)) {
                    from_impls.push(quote! {
                        impl #bounded_generics ::std::convert::From<#payload>
                            for #ident #type_generics
                        {
                            fn from(value: #payload) -> Self {
                                Self::#variant(value)
                            }
                        }
                    });
                }
                encode_arms.push(quote! {
                    Self::#variant(value) => {
                        crate::baml_bridge::baml_value::internal::__BamlValuePrivate::to_baml_in(
                            value,
                            &options[#index],
                            encoder,
                        )
                    }
                });
                throw_arms.push(quote! {
                    Self::#variant(value) => {
                        crate::baml_bridge::baml_value::internal::__BamlValuePrivate::throw_in(
                            value,
                            &options[#index],
                            encoder,
                        )
                    }
                });
                indexed_decodes.push(quote! {
                    if crate::baml_bridge::decode::selected_type_matches(&#arm_ty, &selected_type) {
                        return <#payload as crate::baml_bridge::baml_value::internal::__BamlValuePrivate>::from_baml(v)
                            .map(Self::#variant);
                    }
                });
                trial_decodes.push(quote! {
                    if let ::std::option::Option::Some(value) =
                        crate::baml_bridge::decode::trial::<#payload>(&v)
                    {
                        crate::baml_bridge::decode::release(v);
                        return ::std::result::Result::Ok(Self::#variant(value));
                    }
                });
                serialize_arms.push(quote! {
                    Self::#variant(value) => ::serde::Serialize::serialize(value, serializer)
                });
                let read_arm = quote! {
                    <#payload as ::serde::Deserialize<'de>>::deserialize(json)
                        .map(Self::#variant)
                        .map_err(<__D::Error as ::serde::de::Error>::custom)
                };
                for tag in ctx.analysis.json_tags_in(ty) {
                    if tag.fallback {
                        fallback_arm = Some((read_arm.clone(), tag.literals.clone()));
                    } else {
                        tagged_arms.push((tag.literals.clone(), read_arm.clone()));
                    }
                }
                deserialize_trials.push(quote! {
                    if let ::std::result::Result::Ok(value) =
                        <#payload as ::serde::Deserialize<'de>>::deserialize(
                            ::std::clone::Clone::clone(&json),
                        )
                    {
                        return ::std::result::Result::Ok(Self::#variant(value));
                    }
                });
            }
            UnionArmKind::Literal(literal) => {
                let lit = literal_parts(literal);
                let (wire_ty, base, value, outbound, serialize, json_is, is_it) = (
                    &lit.wire_ty,
                    &lit.base,
                    &lit.value,
                    &lit.outbound,
                    &lit.serialize,
                    &lit.json_is,
                    &lit.is_it,
                );
                baml_ty_options.push(wire_ty.clone());
                variant_defs.push(quote! { #variant });
                encode_arms.push(quote! {
                    Self::#variant => {
                        crate::baml_bridge::baml_value::internal::__BamlValuePrivate::to_baml(
                            &#value,
                            encoder,
                        )
                    }
                });
                throw_arms.push(quote! {
                    Self::#variant => {
                        crate::baml_bridge::baml_value::internal::__BamlValuePrivate::throw_in(
                            &#value,
                            &options[#index],
                            encoder,
                        )
                    }
                });
                indexed_decodes.push(quote! {
                    if crate::baml_bridge::decode::selected_type_matches(&#wire_ty, &selected_type) {
                        let __value = <#base as crate::baml_bridge::baml_value::internal::__BamlValuePrivate>::from_baml(v)?;
                        if #is_it {
                            return ::std::result::Result::Ok(Self::#variant);
                        }
                        return ::std::result::Result::Err(
                            crate::baml_bridge::decode::no_union_arm(#name_str, &crate::baml_bridge::wire::BamlOutboundValue {
                                value: ::std::option::Option::Some(
                                    crate::baml_bridge::wire::baml_outbound_value::Value::#outbound(__value),
                                ),
                            }),
                        );
                    }
                });
                trial_decodes.push(quote! {
                    if let ::std::option::Option::Some(__value) =
                        crate::baml_bridge::decode::trial::<#base>(&v)
                        && #is_it
                    {
                        crate::baml_bridge::decode::release(v);
                        return ::std::result::Result::Ok(Self::#variant);
                    }
                });
                serialize_arms.push(quote! {
                    Self::#variant => #serialize
                });
                deserialize_trials.push(quote! {
                    if #json_is {
                        return ::std::result::Result::Ok(Self::#variant);
                    }
                });
            }
        }
    }

    // A value that fits several arms is matched to the first of them in the
    // order the union is written (rule 9), not the variants' order.
    let in_trial_order = |per_arm: Vec<TokenStream>| -> Vec<TokenStream> {
        union_enum
            .trial_order
            .iter()
            .filter_map(|&index| per_arm.get(index).cloned())
            .collect()
    };
    let trial_decodes = in_trial_order(trial_decodes);
    let deserialize_trials = in_trial_order(deserialize_trials);

    // Only a payload arm fills a slot from the union's; a literal arm is a
    // value that implies its own type.
    let has_payload = union_enum
        .arms
        .iter()
        .any(|arm| matches!(arm.kind, UnionArmKind::Payload(_)));
    // A thrown union value is thrown as its arm, filling the arm's slot: an
    // arm that is a host error the runtime transports is raised.
    let to_baml_in = if has_payload {
        quote! {
            fn to_baml_in(
                &self,
                _slot: &crate::baml_bridge::wire::BamlTy,
                encoder: &mut crate::baml_bridge::baml_value::internal::Encoder,
            ) -> ::std::result::Result<
                crate::baml_bridge::wire::InboundValue,
                crate::baml_bridge::EncodeError,
            > {
                // Each member's slot from the enum's own type: the declared
                // union lists the same members, but in the order it is
                // written there (and a recursive alias names it), while the
                // variants follow the name's order.
                let __own = <Self as crate::baml_bridge::baml_value::internal::__BamlValuePrivate>::baml_ty();
                let options =
                    crate::baml_bridge::baml_value::internal::union_slot_options::<Self>(&__own, #arity);
                match self {
                    #(#encode_arms,)*
                }
            }

            fn throw_in(
                &self,
                _slot: &crate::baml_bridge::wire::BamlTy,
                encoder: &mut crate::baml_bridge::baml_value::internal::Encoder,
            ) -> ::std::result::Result<
                crate::baml_bridge::baml_value::internal::HostThrow,
                crate::baml_bridge::EncodeError,
            > {
                // Each member's slot from the enum's own type: the declared
                // union lists the same members, but in the order it is
                // written there (and a recursive alias names it), while the
                // variants follow the name's order.
                let __own = <Self as crate::baml_bridge::baml_value::internal::__BamlValuePrivate>::baml_ty();
                let options =
                    crate::baml_bridge::baml_value::internal::union_slot_options::<Self>(&__own, #arity);
                match self {
                    #(#throw_arms,)*
                }
            }
        }
    } else {
        quote! {
            fn to_baml_in(
                &self,
                _slot: &crate::baml_bridge::wire::BamlTy,
                encoder: &mut crate::baml_bridge::baml_value::internal::Encoder,
            ) -> ::std::result::Result<
                crate::baml_bridge::wire::InboundValue,
                crate::baml_bridge::EncodeError,
            > {
                match self {
                    #(#encode_arms,)*
                }
            }
        }
    };

    let has_serde = union_enum.arms.iter().all(|arm| match &arm.kind {
        UnionArmKind::Payload(ty) => ctx.analysis.has_serde(ty),
        UnionArmKind::Literal(_) => true,
    });
    let serde_impls = if has_serde {
        let no_arm = format!("value matches no arm of union `{name_str}`");
        let by_tag = fallback_arm.and_then(|(fallback_arm, fallback_literals)| {
            let literals: Vec<_> = tagged_arms.iter().map(|(tags, _)| tags.clone()).collect();
            let tree = tag_tree(&literals, &fallback_literals).ok()?;
            let reads: Vec<_> = tagged_arms.iter().map(|(_, read)| read).collect();
            let pick = pick_by_tag(&tree, &reads, &fallback_literals);
            Some(quote! {
                if json.is_object() {
                    #pick
                    return #fallback_arm;
                }
            })
        });
        let serialize_generics = if param_idents.is_empty() {
            TokenStream::new()
        } else {
            quote! { <#(#param_idents: crate::baml_bridge::BamlValue + ::serde::Serialize),*> }
        };
        quote! {
            #[cfg(feature = "serde")]
            impl #serialize_generics ::serde::Serialize for #ident #type_generics {
                fn serialize<__S: ::serde::Serializer>(
                    &self,
                    serializer: __S,
                ) -> ::std::result::Result<__S::Ok, __S::Error> {
                    match self {
                        #(#serialize_arms,)*
                    }
                }
            }

            #[cfg(feature = "serde")]
            impl<'de #(, #param_idents: crate::baml_bridge::BamlValue + ::serde::Deserialize<'de>)*>
                ::serde::Deserialize<'de> for #ident #type_generics
            {
                fn deserialize<__D: ::serde::Deserializer<'de>>(
                    deserializer: __D,
                ) -> ::std::result::Result<Self, __D::Error> {
                    let json = <crate::baml_bridge::serde_json::Value as ::serde::Deserialize>::deserialize(
                        deserializer,
                    )?;
                    #by_tag
                    #(#deserialize_trials)*
                    ::std::result::Result::Err(<__D::Error as ::serde::de::Error>::custom(#no_arm))
                }
            }
        }
    } else {
        TokenStream::new()
    };

    let derives =
        super::class::std_trait_derives(union_enum.arms.iter().find_map(|arm| match &arm.kind {
            UnionArmKind::Payload(ty) if !ctx.analysis.has_std_traits(ty) => {
                Some(format!("arm `{}`", arm.variant))
            }
            _ => None,
        }));

    let conversions = if ctx.analysis.backend == crate::Backend::Native {
        crate::native::union_impls(union_enum, ctx)
    } else {
        quote! {
        impl #bounded_generics crate::baml_bridge::baml_value::internal::__BamlValuePrivate
            for #ident #type_generics
        {
            fn to_baml(
                &self,
                encoder: &mut crate::baml_bridge::baml_value::internal::Encoder,
            ) -> ::std::result::Result<
                crate::baml_bridge::wire::InboundValue,
                crate::baml_bridge::EncodeError,
            > {
                self.to_baml_in(
                    &<Self as crate::baml_bridge::baml_value::internal::__BamlValuePrivate>::baml_ty(),
                    encoder,
                )
            }

            #to_baml_in

            fn from_baml(
                v: crate::baml_bridge::wire::BamlOutboundValue,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                let (selected_type, v) = crate::baml_bridge::decode::union_selected(v)?;
                if let ::std::option::Option::Some(selected_type) = selected_type {
                    #(#indexed_decodes)*
                    return ::std::result::Result::Err(
                        crate::baml_bridge::decode::refuse_union(#name_str, v),
                    );
                }
                let v = crate::baml_bridge::decode::unwrap(v);
                #(#trial_decodes)*
                ::std::result::Result::Err(crate::baml_bridge::decode::refuse_union(#name_str, v))
            }

            fn baml_ty() -> crate::baml_bridge::wire::BamlTy {
                crate::baml_bridge::baml_value::internal::union_ty(::std::vec![
                    #(#baml_ty_options,)*
                ])
            }
        }
        }
    };

    // Rule 8: a name the previous generator gave this same union stays for
    // one release, deprecated.
    let old_names = union_enum.old_names.iter().map(|old| {
        let old_ident = idents::ident(old);
        let note = format!(
            "renamed to `{name_str}`: a union is named by its members in alphabetical order"
        );
        quote! {
            #[deprecated(note = #note)]
            pub type #old_ident #type_generics = #ident #type_generics;
        }
    });

    Ok(quote! {
        #derives
        pub enum #ident #bounded_generics {
            #(#variant_defs,)*
        }

        #(#old_names)*

        #(#from_impls)*

        #serde_impls

        #conversions
    })
}

/// Emits the single native Bridge3 enum for a synthesized union (no `*Ref`/`*Arg` split).
fn emit_native(union_enum: &UnionEnum, ctx: &TyCtx<'_>) -> Result<TokenStream, SkipWarning> {
    let ident = idents::ident(&union_enum.rust_name);
    let name_str = union_enum.rust_name.as_str();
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

    let old_names = union_enum.old_names.iter().map(|old| {
        let old_ident = idents::ident(old);
        let note = format!(
            "renamed to `{name_str}`: a union is named by its members in alphabetical order"
        );
        quote! {
            #[deprecated(note = #note)]
            pub type #old_ident #type_generics = #ident #type_generics;
        }
    });

    let conversions = crate::native::union_impls(union_enum, ctx);

    Ok(quote! {
        #derives
        pub enum #ident #bounded_generics {
            #(#variant_defs,)*
        }

        #(#old_names)*

        #(#from_impls)*

        #(#slot_impls)*

        #conversions
    })
}

/// The code that returns the member `tree` picks for the object `json`, and
/// falls out of the end for a tag value no member has. The same tree the
/// compiler checked and the engine walks.
fn pick_by_tag(
    tree: &TagTree<baml_base::Literal>,
    reads: &[&TokenStream],
    fallback: &[(String, baml_base::Literal)],
) -> TokenStream {
    let (key, arms) = match tree {
        TagTree::Member(member) => {
            let read = reads[*member];
            return quote! { return #read; };
        }
        TagTree::Read { key, arms } => (key, arms),
    };
    let values = arms.iter().map(|(literal, next)| {
        let holds = literal_holds(literal);
        let next = pick_by_tag(next, reads, fallback);
        quote! { ::std::option::Option::Some(__tag) if #holds => { #next } }
    });
    // Any literal this key could hold says what kind it can be.
    let kinds = arms
        .iter()
        .map(|(literal, _)| literal)
        .chain(
            fallback
                .iter()
                .filter(|(tag, _)| tag == key)
                .map(|(_, literal)| literal),
        )
        .map(|literal| match literal {
            baml_base::Literal::String(_) => quote! { __tag.is_string() },
            baml_base::Literal::Bool(_) => quote! { __tag.is_boolean() },
            _ => quote! { __tag.is_number() },
        });
    let kind = quote! { #(#kinds)||* };
    let wrong_kind = format!("the tag `{key}` holds the wrong kind of value");
    let missing = format!("missing required field `{key}`");
    quote! {
        match json.get(#key) {
            #(#values)*
            ::std::option::Option::Some(__tag) if #kind => {}
            ::std::option::Option::Some(_) => {
                return ::std::result::Result::Err(
                    <__D::Error as ::serde::de::Error>::custom(#wrong_kind),
                );
            }
            ::std::option::Option::None => {
                return ::std::result::Result::Err(
                    <__D::Error as ::serde::de::Error>::custom(#missing),
                );
            }
        }
    }
}

/// Whether `__tag` holds `literal`.
fn literal_holds(literal: &baml_base::Literal) -> TokenStream {
    match literal {
        baml_base::Literal::String(expected) => {
            let expected = expected.as_str();
            quote! { __tag.as_str() == ::std::option::Option::Some(#expected) }
        }
        baml_base::Literal::Int(expected) => {
            quote! { __tag.as_i64() == ::std::option::Option::Some(#expected) }
        }
        baml_base::Literal::Bool(expected) => {
            quote! { __tag.as_bool() == ::std::option::Option::Some(#expected) }
        }
        baml_base::Literal::Float(expected) => {
            let expected = expected.parse::<f64>().unwrap_or(f64::NAN);
            // As the engine compares a float literal.
            quote! {
                __tag
                    .as_f64()
                    .is_some_and(|tag| (tag - #expected).abs() < ::core::primitive::f64::EPSILON)
            }
        }
        baml_base::Literal::Bigint(_) => quote! { false },
    }
}

/// How a literal arm is spelled in the VM back end's codecs.
struct LiteralParts {
    /// Its wire type (a literal type).
    wire_ty: TokenStream,
    /// The Rust type of its value.
    base: TokenStream,
    /// Its value, of `base`.
    value: TokenStream,
    /// The outbound value variant that carries a value of `base`.
    outbound: TokenStream,
    /// Serializing it (serde).
    serialize: TokenStream,
    /// Whether the buffered serde value `json` is it.
    json_is: TokenStream,
    /// Whether `__value`, of `base`, is it.
    is_it: TokenStream,
}

fn literal_parts(literal: &baml_base::Literal) -> LiteralParts {
    let internal = quote! { crate::baml_bridge::baml_value::internal };
    let wire_literal = quote! { crate::baml_bridge::wire::baml_ty_literal::Literal };
    match literal {
        baml_base::Literal::String(text) => {
            let text = text.as_str();
            LiteralParts {
                wire_ty: quote! { #internal::literal_string_ty(#text) },
                base: quote! { ::std::string::String },
                value: quote! { <::std::string::String as ::std::convert::From<&str>>::from(#text) },
                outbound: quote! { StringValue },
                serialize: quote! { serializer.serialize_str(#text) },
                json_is: quote! { json.as_str() == ::std::option::Option::Some(#text) },
                is_it: quote! { __value == #text },
            }
        }
        baml_base::Literal::Int(int) => LiteralParts {
            wire_ty: quote! { #internal::literal_ty(#wire_literal::IntValue(#int)) },
            base: quote! { ::core::primitive::i64 },
            value: quote! { #int },
            outbound: quote! { IntValue },
            serialize: quote! { serializer.serialize_i64(#int) },
            json_is: quote! { json.as_i64() == ::std::option::Option::Some(#int) },
            is_it: quote! { __value == #int },
        },
        baml_base::Literal::Bool(boolean) => LiteralParts {
            wire_ty: quote! { #internal::literal_ty(#wire_literal::BoolValue(#boolean)) },
            base: quote! { ::core::primitive::bool },
            value: quote! { #boolean },
            outbound: quote! { BoolValue },
            serialize: quote! { serializer.serialize_bool(#boolean) },
            json_is: quote! { json.as_bool() == ::std::option::Option::Some(#boolean) },
            is_it: if *boolean {
                quote! { __value }
            } else {
                quote! { !__value }
            },
        },
        baml_base::Literal::Float(text) => {
            let float = text.parse::<f64>().unwrap_or(f64::NAN);
            let text = text.as_str();
            LiteralParts {
                wire_ty: quote! {
                    #internal::literal_ty(#wire_literal::FloatValue(
                        <::std::string::String as ::std::convert::From<&str>>::from(#text),
                    ))
                },
                base: quote! { ::core::primitive::f64 },
                value: quote! { #float },
                outbound: quote! { FloatValue },
                serialize: quote! { serializer.serialize_f64(#float) },
                json_is: quote! {
                    json.as_f64().is_some_and(|__float| __float.to_bits() == #float.to_bits())
                },
                is_it: quote! { __value.to_bits() == #float.to_bits() },
            }
        }
        // `unions::shape_error` keeps bigint literal members out.
        baml_base::Literal::Bigint(_) => unreachable!("a bigint literal is never a union arm"),
    }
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

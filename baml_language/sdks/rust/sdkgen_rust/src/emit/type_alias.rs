//! Type-alias emission: a plain `pub type` item.
//!
//! Alias references resolve as paths to these items, and Rust aliases
//! are transparent — so no conversion impls are needed; the item exists
//! to keep the user's named types on the SDK surface.
//!
//! A recursive alias whose body is a union is a `pub type` of the union's
//! enum, which breaks the cycle (`type RecList = int | RecList[]` is
//! `pub type RecList = IntOrRecListList`). One whose body is not a union
//! cannot be a Rust `type` (`E0391`): it is a struct around its body
//! (`pub struct Nested(pub Vec<Nested>)`).

use baml_sdkgen_types::{Name, TypeAlias};
use proc_macro2::TokenStream;
use quote::quote;

use crate::{
    SkipWarning, idents,
    translate_ty::{self, TyCtx},
};

/// Emit the `pub type` item for an alias the analysis marked emitted.
///
/// A translation failure here means the analysis and the translator
/// disagree on the supported subset — a generator bug; the caller
/// escalates rather than skipping.
pub(crate) fn emit(
    name: &Name,
    alias: &TypeAlias,
    ctx: &TyCtx<'_>,
) -> Result<TokenStream, SkipWarning> {
    let ident = idents::ident(ctx.analysis.names.type_name(name));
    // The recursive stdlib `json` alias has no Rust `type` of its own
    // expansion; its item names the bridge's JSON value instead.
    if translate_ty::is_canonical_json(name) {
        return Ok(quote! {
            /// An untyped JSON value: BAML's `json`, as `serde_json::Value`
            /// (see `baml_bridge::Json` for how numbers cross).
            pub type #ident = crate::baml_bridge::Json;
        });
    }
    if ctx.analysis.is_newtype_alias(name) {
        return newtype(name, alias, ctx);
    }
    let native = ctx.analysis.backend == crate::Backend::Native;
    let rhs = if native {
        crate::bridge3::ref_ty(&alias.resolves_to, ctx)
    } else {
        translate_ty::translate(&alias.resolves_to, ctx)
    }
    .map_err(|u| {
        SkipWarning::new(
            name,
            format!(
                "generator bug: analysis accepted this alias but translation failed: {}",
                u.reason
            ),
        )
    })?;
    Ok(quote! {
        pub type #ident = #rhs;
    })
}

/// The struct of a recursive alias whose body is not a union.
fn newtype(name: &Name, alias: &TypeAlias, ctx: &TyCtx<'_>) -> Result<TokenStream, SkipWarning> {
    let ident = idents::ident(ctx.analysis.names.type_name(name));
    let native = ctx.analysis.backend == crate::Backend::Native;
    let body = if native {
        crate::bridge3::ref_ty(&alias.resolves_to, ctx)
    } else {
        translate_ty::translate(&alias.resolves_to, ctx)
    }
    .map_err(|u| {
        SkipWarning::new(
            name,
            format!(
                "generator bug: analysis accepted this alias but translation failed: {}",
                u.reason
            ),
        )
    })?;
    let fqn = name.to_string();
    let doc = format!(
        "BAML's recursive alias `{}`: a struct around its body, which Rust cannot alias.",
        name.name()
    );
    let codecs = if ctx.analysis.backend == crate::Backend::Native {
        crate::native::newtype_impls(name, &ident, &alias.resolves_to, ctx)
    } else {
        quote! {
            impl crate::baml_bridge::baml_value::internal::__BamlValuePrivate for #ident {
                fn to_baml(
                    &self,
                    encoder: &mut crate::baml_bridge::baml_value::internal::Encoder,
                ) -> ::std::result::Result<
                    crate::baml_bridge::wire::InboundValue,
                    crate::baml_bridge::EncodeError,
                > {
                    crate::baml_bridge::baml_value::internal::__BamlValuePrivate::to_baml(&self.0, encoder)
                }

                fn from_baml(
                    v: crate::baml_bridge::wire::BamlOutboundValue,
                ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                    <#body as crate::baml_bridge::baml_value::internal::__BamlValuePrivate>::from_baml(v)
                        .map(Self)
                }

                fn baml_ty() -> crate::baml_bridge::wire::BamlTy {
                    crate::baml_bridge::baml_value::internal::type_alias_ty(#fqn)
                }
            }
        }
    };
    Ok(quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, PartialEq)]
        pub struct #ident(pub #body);

        #codecs
    })
}

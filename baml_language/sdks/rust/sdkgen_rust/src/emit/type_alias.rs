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

pub(crate) fn emit(
    name: &Name,
    alias: &TypeAlias,
    ctx: &TyCtx<'_>,
) -> Result<TokenStream, SkipWarning> {
    let ident = idents::ident(ctx.analysis.names.type_name(name));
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
    let rhs = crate::bridge3::ref_ty(&alias.resolves_to, ctx).map_err(|u| {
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

fn newtype(name: &Name, alias: &TypeAlias, ctx: &TyCtx<'_>) -> Result<TokenStream, SkipWarning> {
    let ident = idents::ident(ctx.analysis.names.type_name(name));
    let body = crate::bridge3::ref_ty(&alias.resolves_to, ctx).map_err(|u| {
        SkipWarning::new(
            name,
            format!(
                "generator bug: analysis accepted this alias but translation failed: {}",
                u.reason
            ),
        )
    })?;
    let doc = format!(
        "BAML's recursive alias `{}`: a struct around its body, which Rust cannot alias.",
        name.name()
    );
    let codecs = crate::native::newtype_impls(name, &ident, &alias.resolves_to, ctx);
    Ok(quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, PartialEq)]
        pub struct #ident(pub #body);

        #codecs
    })
}

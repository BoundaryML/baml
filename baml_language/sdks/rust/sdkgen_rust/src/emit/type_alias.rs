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
            pub type #ident = ::baml_bridge::Json;
        });
    }
    let rhs = translate_ty::translate(&alias.resolves_to, ctx).map_err(|u| {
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

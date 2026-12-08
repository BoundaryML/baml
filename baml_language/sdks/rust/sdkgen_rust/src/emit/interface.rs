//! A BAML interface that a typed projection names (`T.Item`): a trait with
//! its associated types, and an `impl` per implementation whose types this
//! SDK has.
//!
//! ```text
//! pub trait Source { type Item: ::baml_bridge::BamlValue; }
//! impl Source for crate::TextSource { type Item = ::std::string::String; }
//! impl<V: ::baml_bridge::BamlValue> Source for crate::Boxed<V> { type Item = V; }
//! ```

use baml_sdkgen_types::{Interface, Name};
use proc_macro2::TokenStream;
use quote::quote;

use crate::{idents, translate_ty, translate_ty::TyCtx};

pub(crate) fn emit(name: &Name, interface: &Interface, ctx: &TyCtx<'_>) -> TokenStream {
    let analysis = ctx.analysis;
    let trait_ident = idents::ident(analysis.names.type_name(name));
    let doc = format!(
        " The BAML interface `{}`: its associated types, so a generic function \
         can return `T::{}` for the `T` it is called with.",
        name.name(),
        interface
            .associated_types
            .first()
            .map_or("Item", |assoc| assoc.name.as_str())
    );
    let associated = interface.associated_types.iter().map(|assoc| {
        let ident = idents::ident(assoc.name.as_str());
        quote! { type #ident: ::baml_bridge::BamlValue; }
    });
    let impls = interface
        .implementations
        .iter()
        .filter_map(|implementation| {
            let params: Vec<String> = implementation
                .generic_params
                .iter()
                .map(ToString::to_string)
                .collect();
            let impl_ctx = TyCtx {
                analysis,
                unions: ctx.unions,
                leaf: ctx.leaf,
                boxing_for: None,
                generic_params: &params,
            };
            // An implementor this SDK has no type for (a skipped class) gets no
            // `impl`: a function cannot be called with it anyway.
            let for_ty = translate_ty::translate(&implementation.for_ty, &impl_ctx).ok()?;
            let bindings = interface
                .associated_types
                .iter()
                .map(|assoc| {
                    let ident = idents::ident(assoc.name.as_str());
                    // The implementation's binding, else the interface's default.
                    let bound = implementation
                        .associated_types
                        .iter()
                        .find(|(n, _)| *n == assoc.name)
                        .map(|(_, ty)| ty)
                        .or(assoc.default.as_ref())?;
                    let ty = translate_ty::translate(bound, &impl_ctx).ok()?;
                    Some(quote! { type #ident = #ty; })
                })
                .collect::<Option<Vec<_>>>()?;
            let generics = if params.is_empty() {
                TokenStream::new()
            } else {
                let decls = params.iter().map(|p| {
                    let ident = idents::ident(p);
                    quote! { #ident: ::baml_bridge::BamlValue }
                });
                quote! { <#(#decls),*> }
            };
            Some(quote! {
                impl #generics #trait_ident for #for_ty {
                    #(#bindings)*
                }
            })
        });
    quote! {
        #[doc = #doc]
        pub trait #trait_ident {
            #(#associated)*
        }
        #(#impls)*
    }
}

use baml_sdkgen_types::{Enum, Name};
use proc_macro2::TokenStream;
use quote::quote;

use super::function::doc_attrs;
use crate::{analyze::Analysis, idents};

pub(crate) fn emit(name: &Name, enum_: &Enum, analysis: &Analysis) -> TokenStream {
    let ident = idents::ident(analysis.names.type_name(name));
    let docs = doc_attrs(enum_.docstring.as_deref());
    let variant_defs = enum_.variants.iter().map(|variant| {
        let variant_ident = idents::ident(analysis.names.variant(name, &variant.name));
        let variant_docs = doc_attrs(variant.docstring.as_deref());
        quote! {
            #(#variant_docs)*
            #variant_ident
        }
    });
    let definition = quote! {
        #(#docs)*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #ident {
            #(#variant_defs,)*
        }
    };
    let codecs = crate::native::enum_impls(name, enum_, analysis);
    quote! { #definition #codecs }
}

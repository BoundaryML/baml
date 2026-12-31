//! Enum emission: a fieldless Rust enum plus the value conversions.
//! Variant identifiers come from the BAML variant names (respelled under
//! `naming_convention = "language"`); the wire carries
//! each variant's declared *value*, so both conversion directions match
//! on the value string, never the Rust identifier. Under the `serde`
//! feature a variant is its JSON string, its `@json.rename` or its name, as
//! in BAML's own JSON.
//!
//! The impl shape is pinned by the hand-written executable spec in
//! `bridge_rust/tests/conversions.rs`.

use baml_sdkgen_types::{Enum, Name};
use proc_macro2::TokenStream;
use quote::quote;

use super::function::doc_attrs;
use crate::{analyze::Analysis, idents, names::RustNames};

pub(crate) fn emit(name: &Name, enum_: &Enum, names: &RustNames) -> TokenStream {
    let (definition, conversions) = parts(name, enum_, names);
    quote! { #definition #conversions }
}

/// The enum on the native back end: the same type, with the codecs of the
/// library's byte format in place of the bridge's conversions.
pub(crate) fn emit_native(name: &Name, enum_: &Enum, analysis: &Analysis) -> TokenStream {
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

/// The enum's definition, and its bridge conversions.
fn parts(name: &Name, enum_: &Enum, names: &RustNames) -> (TokenStream, TokenStream) {
    let fqn = name.to_string();
    let ident = idents::ident(names.type_name(name));
    let docs = doc_attrs(enum_.docstring.as_deref());

    let mut variant_defs = Vec::new();
    let mut encode_arms = Vec::new();
    let mut decode_arms = Vec::new();
    for variant in &enum_.variants {
        let variant_ident = idents::ident(names.variant(name, &variant.name));
        let value = variant.value.as_str();
        let variant_docs = doc_attrs(variant.docstring.as_deref());
        let json_string = variant
            .json_rename
            .as_deref()
            .unwrap_or(variant.name.as_str());
        let serde_rename = (variant_ident != json_string || json_string.starts_with("r#"))
            .then(|| quote! { #[cfg_attr(feature = "serde", serde(rename = #json_string))] });
        variant_defs.push(quote! {
            #(#variant_docs)*
            #serde_rename
            #variant_ident
        });
        encode_arms.push(quote! { Self::#variant_ident => #value });
        decode_arms.push(quote! { #value => ::std::result::Result::Ok(Self::#variant_ident) });
    }

    let definition = quote! {
        #(#docs)*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[cfg_attr(feature = "serde", derive(::serde::Serialize, ::serde::Deserialize))]
        pub enum #ident {
            #(#variant_defs,)*
        }
    };
    let conversions = quote! {
        impl crate::baml_bridge::baml_value::internal::__BamlValuePrivate for #ident {
            fn to_baml(
                &self,
                _encoder: &mut crate::baml_bridge::baml_value::internal::Encoder,
            ) -> ::std::result::Result<
                crate::baml_bridge::wire::InboundValue,
                crate::baml_bridge::EncodeError,
            > {
                ::std::result::Result::Ok(crate::baml_bridge::encode::enum_value(#fqn, match self {
                    #(#encode_arms,)*
                }))
            }

            fn from_baml(
                v: crate::baml_bridge::wire::BamlOutboundValue,
            ) -> ::std::result::Result<Self, crate::baml_bridge::DecodeError> {
                match crate::baml_bridge::decode::enum_variant(v, #fqn)?.as_str() {
                    #(#decode_arms,)*
                    other => ::std::result::Result::Err(
                        crate::baml_bridge::DecodeError::UnknownEnumVariant {
                            enum_fqn: #fqn,
                            got: other.to_string(),
                        },
                    ),
                }
            }

            fn baml_ty() -> crate::baml_bridge::wire::BamlTy {
                crate::baml_bridge::baml_value::internal::enum_ty(#fqn)
            }
        }
    };
    (definition, conversions)
}

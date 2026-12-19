use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::types::NativeClassDef;

const PANICS_NAMESPACE: &str = "baml.panics";

pub fn generate_panic_enums(class_defs: &[NativeClassDef]) -> String {
    let panics: Vec<&NativeClassDef> = class_defs
        .iter()
        .filter(|c| c.namespace_prefix == PANICS_NAMESPACE)
        .collect();

    assert!(
        !panics.is_empty(),
        "no panic classes found in namespace {PANICS_NAMESPACE} — is panics.baml registered?"
    );

    let tokens = generate_panic_class_enum(&panics);
    crate::format_tokens(&tokens)
}

fn generate_panic_class_enum(panics: &[&NativeClassDef]) -> TokenStream {
    let variant_idents: Vec<_> = panics.iter().map(|p| format_ident!("{}", p.name)).collect();
    let fqns: Vec<String> = panics
        .iter()
        .map(|p| format!("{PANICS_NAMESPACE}.{}", p.name))
        .collect();
    let names: Vec<&str> = panics.iter().map(|p| p.name.as_str()).collect();
    let items: Vec<TokenStream> = panics
        .iter()
        .map(|p| crate::lang_item::lang_item_tokens(PANICS_NAMESPACE, &p.name))
        .collect();

    quote! {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum PanicClass {
            #(#variant_idents,)*
        }

        impl PanicClass {
            pub const fn fqn(&self) -> &'static str {
                match self {
                    #(PanicClass::#variant_idents => #fqns,)*
                }
            }

            pub const fn name(&self) -> &'static str {
                match self {
                    #(PanicClass::#variant_idents => #names,)*
                }
            }

            pub const fn item(&self) -> ::baml_base::LangItem {
                match self {
                    #(PanicClass::#variant_idents => #items,)*
                }
            }

            pub const ALL: &[PanicClass] = &[
                #(PanicClass::#variant_idents,)*
            ];

            pub const ALL_NAMES: &[&str] = &[
                #(#names,)*
            ];

            pub fn from_name(name: &str) -> Option<PanicClass> {
                match name {
                    #(#names => Some(PanicClass::#variant_idents),)*
                    _ => None,
                }
            }
        }
    }
}

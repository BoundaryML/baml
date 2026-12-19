use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::types::NativeClassDef;

const ERRORS_NAMESPACE: &str = "baml.errors";

pub fn generate_error_enums(class_defs: &[NativeClassDef]) -> String {
    let errors: Vec<&NativeClassDef> = class_defs
        .iter()
        .filter(|c| c.namespace_prefix == ERRORS_NAMESPACE)
        .collect();

    if errors.is_empty() {
        return format!(
            "compile_error!(\"no error classes found in namespace {ERRORS_NAMESPACE}\")"
        );
    }

    let tokens = generate_error_class_enum(&errors);
    crate::format_tokens(&tokens)
}

fn generate_error_class_enum(errors: &[&NativeClassDef]) -> TokenStream {
    let variant_idents: Vec<_> = errors.iter().map(|e| format_ident!("{}", e.name)).collect();
    let fqns: Vec<String> = errors
        .iter()
        .map(|e| format!("{ERRORS_NAMESPACE}.{}", e.name))
        .collect();
    let names: Vec<&str> = errors.iter().map(|e| e.name.as_str()).collect();
    let items: Vec<TokenStream> = errors
        .iter()
        .map(|e| crate::lang_item::lang_item_tokens(ERRORS_NAMESPACE, &e.name))
        .collect();

    quote! {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum ErrorClass {
            #(#variant_idents,)*
        }

        impl ErrorClass {
            pub const fn fqn(&self) -> &'static str {
                match self {
                    #(ErrorClass::#variant_idents => #fqns,)*
                }
            }

            pub const fn name(&self) -> &'static str {
                match self {
                    #(ErrorClass::#variant_idents => #names,)*
                }
            }

            pub const fn item(&self) -> ::baml_base::LangItem {
                match self {
                    #(ErrorClass::#variant_idents => #items,)*
                }
            }

            pub const ALL: &[ErrorClass] = &[
                #(ErrorClass::#variant_idents,)*
            ];

            pub const ALL_NAMES: &[&str] = &[
                #(#names,)*
            ];

            pub fn from_name(name: &str) -> Option<ErrorClass> {
                match name {
                    #(#names => Some(ErrorClass::#variant_idents),)*
                    _ => None,
                }
            }
        }
    }
}

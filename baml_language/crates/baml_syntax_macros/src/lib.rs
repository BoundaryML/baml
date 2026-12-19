use proc_macro::TokenStream;
use syn::{DeriveInput, parse_macro_input};

mod derive;
mod token_table;
mod tree;

#[proc_macro]
pub fn define_tree(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as tree::TreeInput);
    tree::emit(&input).into()
}

#[proc_macro_derive(Node)]
pub fn derive_node(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::node(&input)
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

#[proc_macro_derive(Walk)]
pub fn derive_walk(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::walk(&input)
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

#[proc_macro_derive(AnyNode)]
pub fn derive_any_node(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::any_node(&input)
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

#[proc_macro_derive(TokenTable, attributes(group, describe, spelling))]
pub fn derive_token_table(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    token_table::token_table(&input)
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

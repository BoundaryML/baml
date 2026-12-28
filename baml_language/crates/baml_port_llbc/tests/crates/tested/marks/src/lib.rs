//! Attribute macros that write tests, as a property testing crate's do: each
//! makes a test without parameters of a function with one, which it gives the
//! value written in the attribute.

use proc_macro::{Delimiter, Group, TokenStream, TokenTree};

/// The function `item` without its parameter, which is a local with `value`,
/// under the attributes `marks`.
fn made(value: &TokenStream, item: TokenStream, marks: &str) -> TokenStream {
    let tokens = |text: &str| text.parse::<TokenStream>().unwrap();
    let mut out: Vec<TokenTree> = tokens(marks).into_iter().collect();
    let mut parameter = None;
    for token in item {
        match token {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis && parameter.is_none() => {
                parameter = Some(g.stream());
                out.push(Group::new(Delimiter::Parenthesis, TokenStream::new()).into());
            }
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => {
                let mut body = tokens("let");
                body.extend(parameter.clone());
                body.extend(tokens("="));
                body.extend(value.clone());
                body.extend(tokens(";"));
                body.extend(g.stream());
                out.push(Group::new(Delimiter::Brace, body).into());
            }
            token => out.push(token),
        }
    }
    out.into_iter().collect()
}

/// A test that is a function like any other where no harness is.
#[proc_macro_attribute]
pub fn with(value: TokenStream, item: TokenStream) -> TokenStream {
    made(
        &value,
        item,
        "#[cfg_attr(test, ::core::prelude::v1::test)] #[cfg_attr(not(test), allow(dead_code))]",
    )
}

/// A test that only a harness has: rustc removes it elsewhere.
#[proc_macro_attribute]
pub fn harness(value: TokenStream, item: TokenStream) -> TokenStream {
    made(&value, item, "#[::core::prelude::v1::test]")
}

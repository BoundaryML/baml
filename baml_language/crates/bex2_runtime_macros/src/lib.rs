//! Procedural macros behind `bex2_runtime`'s C-ABI helpers.

use proc_macro::TokenStream;
use proc_macro2::Span;
use quote::quote;
use syn::{
    Error, Expr, FnArg, Ident, ItemFn, Pat, Result, Token,
    parse::{Parse, ParseStream},
    parse_macro_input,
};

/// Runs the body of a function on the stack of the worker's thread, through
/// `crate::thread_stack::on_thread_stack`.
///
/// For a helper that compiled code calls on the stack of a task and that
/// recurses into a value or a type, or that needs much stack. There it cannot
/// call compiled code or suspend.
///
/// The first parameter must be the worker, as a reference or a pointer.
/// With `unless(condition)`, the body stays on the current stack when
/// `condition`, which can use the parameters, is true. That is for arguments
/// that need little stack, so that they do not pay for the switch.
#[proc_macro_attribute]
pub fn on_thread_stack(args: TokenStream, item: TokenStream) -> TokenStream {
    let Unless(unless) = parse_macro_input!(args as Unless);
    let function = parse_macro_input!(item as ItemFn);
    expand(unless.as_ref(), function)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

struct Unless(Option<Expr>);

impl Parse for Unless {
    fn parse(input: ParseStream) -> Result<Self> {
        if input.is_empty() {
            return Ok(Self(None));
        }
        let name: Ident = input.parse()?;
        if name != "unless" {
            return Err(Error::new_spanned(name, "expected `unless(condition)`"));
        }
        let condition;
        syn::parenthesized!(condition in input);
        let unless = condition.parse()?;
        condition.parse::<Option<Token![,]>>()?;
        Ok(Self(Some(unless)))
    }
}

fn expand(unless: Option<&Expr>, function: ItemFn) -> Result<proc_macro2::TokenStream> {
    let ItemFn {
        attrs,
        vis,
        sig,
        block,
    } = function;
    let worker = match sig.inputs.first() {
        Some(FnArg::Typed(first)) => match &*first.pat {
            Pat::Ident(name) => &name.ident,
            pat => return Err(Error::new_spanned(pat, "the worker needs a name")),
        },
        _ => {
            return Err(Error::new_spanned(
                &sig,
                "the first parameter must be the worker",
            ));
        }
    };
    // Names that the body cannot see.
    let switch = Ident::new("switch", Span::mixed_site());
    let current = Ident::new("current", Span::mixed_site());
    let condition = match unless {
        Some(condition) => quote!(!(#condition)),
        None => quote!(true),
    };
    Ok(quote! {
        #(#attrs)*
        #vis #sig {
            let #current: *const ::bex2_abi::OSWorker = &raw const *#worker;
            let #switch = #condition;
            crate::thread_stack::on_thread_stack_if(#switch, #current, || #block)
        }
    })
}

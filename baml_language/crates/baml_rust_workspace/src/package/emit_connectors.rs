//! Writes the `extern "C"` functions that compiled BAML calls.
//!
//! They are a crate of their own, because they call the package's Rust, which
//! itself uses the generated types.

use baml_bcu::{RustCallAbi, ScalarAbi};
use proc_macro2::{Literal, TokenStream};
use quote::{format_ident, quote};

use super::{
    PACKAGE_ALIAS,
    emit_traits::trait_path,
    plan::{Function, Mode, NAMESPACE_TRAIT, Owner, Traits},
    syntax::{Form, Syntax},
    types::{ItemPath, RustTy},
};
use crate::ident::rust_ident;

/// `types` and `user` are the generated crate and the package's own one.
pub(super) fn connectors(
    syntax: &Syntax<'_>,
    traits: &Traits,
    types: &TokenStream,
    user: &TokenStream,
) -> TokenStream {
    let alias = format_ident!("{PACKAGE_ALIAS}");
    let package = quote!(#user::#alias);
    let functions = traits.iter().flat_map(|(path, item)| {
        let name = trait_path(types, path);
        let target = match item.owner {
            Owner::Namespace { .. } | Owner::Class => package.clone(),
            Owner::RustClass => {
                let class = rust_ident(&path.name);
                let namespace = trait_path(
                    types,
                    &ItemPath {
                        modules: path.modules.clone(),
                        name: NAMESPACE_TRAIT.to_owned(),
                    },
                );
                quote!(<#package as #namespace>::#class)
            }
        };
        item.functions.iter().map(move |function| {
            let function_name = rust_ident(&function.name);
            let call = quote!(<#target as #name>::#function_name);
            connector(syntax, function, &call)
        })
    });
    quote! {
        use #types::glue::{self, BamlCtx, RawVal};

        /// Fails to link with a BAML runtime of another version.
        #[used]
        static ABI: fn() = glue::verify_abi_link;

        #(#functions)*
    }
}

fn connector(syntax: &Syntax<'_>, function: &Function, call: &TokenStream) -> TokenStream {
    let symbol = format_ident!("{}", function.symbol);
    let doc = format!(" `{}`", function.path);
    let type_arity = match &function.abi {
        RustCallAbi::BareScalar { params, ret, .. } => {
            return bare_scalar(&symbol, &doc, params, *ret, call);
        }
        RustCallAbi::MarshaledSync { type_arity, .. } | RustCallAbi::Async { type_arity, .. } => {
            *type_arity
        }
    };
    let args = Args {
        function,
        return_type: Literal::usize_unsuffixed(function.arg_count() + type_arity),
    };
    let ret = syntax.ty(&function.ret, Form::Name);
    let error = syntax.error_or_never(&function.throws);
    let return_type = &args.return_type;
    let write = |ty: TokenStream| {
        if function.throws == RustTy::Never {
            quote!(glue::write::<#ret>(ctx, out, #ty, result);)
        } else {
            quote!(glue::write_result::<#ret, #error>(ctx, out, #ty, result);)
        }
    };

    let body = match function.mode {
        Mode::Async => {
            let (bind, names) = args.held();
            return quote! {
                #[doc = #doc]
                #[unsafe(no_mangle)]
                unsafe extern "C" fn #symbol(
                    ctx: *mut BamlCtx,
                    argv: *const RawVal,
                ) -> *mut ::std::ffi::c_void {
                    unsafe {
                        glue::catch_async_start(ctx, || {
                            glue::start_async::<#ret, _, #error, _, _>(
                                ctx,
                                argv,
                                #return_type,
                                |mut baml, cx| {
                                    #bind
                                    async move { #call(#names).await }
                                },
                            )
                        })
                    }
                }
            };
        }
        Mode::Writes => {
            let (bind, names) = args.held();
            let write = write(quote!(return_type));
            quote! {
                glue::with_baml(ctx, |baml, cx| {
                    let return_type = glue::ReturnType::hold(cx, argv, #return_type);
                    #bind
                    let result = #call(#names);
                    #write
                });
            }
        }
        Mode::Plain if function.needs_no_objects() => {
            let (bind, names) = args.held();
            let write = write(quote!(return_type));
            quote! {
                glue::with_baml(ctx, |_, cx| {
                    let return_type = glue::ReturnType::hold(cx, argv, #return_type);
                    #bind
                    let result = glue::while_collector_runs(ctx, || #call(#names));
                    #write
                });
            }
        }
        Mode::Plain => {
            let values = args.read();
            let write = write(quote!(glue::ReturnType::read(argv, #return_type)));
            quote! {
                let result = #call(#values);
                #write
            }
        }
    };
    quote! {
        #[doc = #doc]
        #[unsafe(no_mangle)]
        unsafe extern "C" fn #symbol(
            ctx: *mut BamlCtx,
            argv: *const RawVal,
            out: *mut RawVal,
        ) {
            unsafe { glue::catch_sync(ctx, out, || { #body }) }
        }
    }
}

/// The arguments of a call, which are in `argv` as the declared ones, then the
/// type arguments, then the return type.
struct Args<'f> {
    function: &'f Function,
    return_type: Literal,
}

impl Args<'_> {
    /// Where in `argv` each Rust argument is, in the order of the Rust function.
    /// `baml` goes between the object of a Rust class and the others.
    fn places(&self) -> (Option<usize>, Vec<usize>) {
        let function = self.function;
        let own = usize::from(function.has_self);
        let types = function
            .type_params
            .iter()
            .map(|(index, _)| function.arg_count() + index);
        let params = (0..function.params.len()).map(|index| own + index);
        (
            function.has_self.then_some(0),
            types.chain(params).collect(),
        )
    }

    fn read(&self) -> TokenStream {
        let (this, rest) = self.places();
        let values = this.into_iter().chain(rest).map(|index| {
            let index = Literal::usize_unsuffixed(index);
            quote!(glue::read_arg(argv, #index))
        });
        quote!(#(#values),*)
    }

    /// Lines that take every argument before the function runs, and the
    /// arguments for the call.
    fn held(&self) -> (TokenStream, TokenStream) {
        let (this, rest) = self.places();
        let name = |index: &usize| format_ident!("arg{index}");
        let bind = this.iter().chain(&rest).map(|index| {
            let (name, index) = (name(index), Literal::usize_unsuffixed(*index));
            quote!(let #name = glue::hold_arg(cx, argv, #index);)
        });
        let this = this.iter().map(name);
        let baml = match self.function.mode {
            Mode::Plain => quote!(),
            Mode::Writes => quote!(baml,),
            Mode::Async => quote!(&mut baml,),
        };
        let rest = rest.iter().map(name);
        (quote!(#(#bind)*), quote!(#(#this,)* #baml #(#rest),*))
    }
}

/// A function on numbers and bools, which BAML calls like any C function.
fn bare_scalar(
    symbol: &proc_macro2::Ident,
    doc: &str,
    params: &[ScalarAbi],
    ret: Option<ScalarAbi>,
    call: &TokenStream,
) -> TokenStream {
    let names: Vec<_> = (0..params.len())
        .map(|index| format_ident!("arg{index}"))
        .collect();
    let types = params.iter().map(|ty| scalar(*ty));
    let ret = ret.map(|ty| {
        let ty = scalar(ty);
        quote!(-> #ty)
    });
    quote! {
        #[doc = #doc]
        #[unsafe(no_mangle)]
        unsafe extern "C" fn #symbol(ctx: *mut BamlCtx, #(#names: #types),*) #ret {
            unsafe { glue::catch_bare_scalar(ctx, || #call(#(#names),*)) }
        }
    }
}

fn scalar(ty: ScalarAbi) -> TokenStream {
    match ty {
        ScalarAbi::Int => quote!(i64),
        ScalarAbi::Float => quote!(f64),
        ScalarAbi::Bool => quote!(bool),
    }
}

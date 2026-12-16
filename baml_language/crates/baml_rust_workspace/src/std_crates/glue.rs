//! `glue.rs` of a standard library crate: an `extern "C"` function for each of
//! its `rust function`s, which compiled BAML calls.
//!
//! [`RustCallAbi`](baml_bcu::RustCallAbi) describes the parameters. `argv` has
//! the arguments, and then the type arguments.

use proc_macro2::{Ident, TokenStream};
use quote::quote;

use super::{
    marshal::{from_raw, is_written_out, to_raw},
    plan::{CallMode, RustFn, StdCrate, StdTy, Throws, TraitOwner},
    types::{locals, owned_ty, rust_class, type_path},
};
use crate::ident::rust_ident;

pub(super) fn emit(std_crate: &StdCrate) -> TokenStream {
    let classes = std_crate.rust_classes.iter().map(rust_class);
    let markers = std_crate
        .rust_classes
        .iter()
        .map(|path| type_path(&quote! { crate::bindings }, path));
    let functions = std_crate
        .traits
        .iter()
        .flat_map(|(owner, functions)| functions.iter().map(move |f| extern_fn(owner, f)));
    quote! {
        use ::baml_native_rt::{BamlCtx, __glue};
        use ::baml_native_rt::__glue::RawVal;

        #(
            impl ::baml_native_rt::RustClassBacking for #classes {
                type Marker = #markers::Instance;
            }
        )*
        #(#functions)*
    }
}

fn extern_fn(owner: &TraitOwner, function: &RustFn) -> TokenStream {
    let (implementor, class) = match owner {
        TraitOwner::Namespace(_) => (quote! { crate::Natives }, None),
        TraitOwner::Class { path, is_rust } => {
            let implementor = if *is_rust {
                rust_class(path)
            } else {
                quote! { crate::Natives }
            };
            let class = rust_ident(&path.name);
            (implementor, Some(quote! { ::#class }))
        }
    };
    let modules = owner.modules().iter().map(|module| rust_ident(module));
    let name = rust_ident(&function.name);
    let callee = quote! { <#implementor as crate::bindings #(::#modules)* #class ::Rust>::#name };

    if function.mode == CallMode::BareScalar {
        return bare_scalar_fn(function, &callee);
    }
    let (read_args, args) = args(function, &implementor);
    let call = quote! { #callee(#(#args),*) };
    let body = match function.mode {
        CallMode::GcSync => quote! {
            let mut gc = __glue::enter_gc(ctx);
            #(#read_args)*
            let res = #call;
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        },
        CallMode::GcAsync => quote! {
            __glue::spawn_gc_async(ctx, |cx| {
                #(#read_args)*
                async move {
                    let mut cx = cx;
                    #call.await
                }
            })
        },
        _ => {
            let call = call_owned(function, &call);
            quote! {
                #(#read_args)*
                #call
            }
        }
    };

    let symbol = rust_ident(&function.symbol);
    if function.mode.is_async() {
        quote! {
            #[unsafe(no_mangle)]
            pub extern "C" fn #symbol(
                ctx: *mut BamlCtx,
                argv: *const RawVal,
            ) -> *mut ::core::ffi::c_void {
                __glue::verify_abi_link();
                unsafe {
                    __glue::catch_async_start(ctx, || {
                        #body
                    })
                }
            }
        }
    } else {
        quote! {
            #[unsafe(no_mangle)]
            pub extern "C" fn #symbol(
                ctx: *mut BamlCtx,
                argv: *const RawVal,
                out: *mut RawVal,
            ) {
                __glue::verify_abi_link();
                unsafe {
                    __glue::catch_sync(ctx, out, || {
                        #body
                    });
                }
            }
        }
    }
}

fn bare_scalar_fn(function: &RustFn, callee: &TokenStream) -> TokenStream {
    let symbol = rust_ident(&function.symbol);
    let args = locals("arg_", function.params.len());
    let scalar = |ty| owned_ty(&TokenStream::new(), ty);
    let types = function.params.iter().map(|(_, ty)| scalar(ty));
    let output = (function.return_ty != StdTy::Null).then(|| {
        let ty = scalar(&function.return_ty);
        quote! { -> #ty }
    });
    quote! {
        #[unsafe(no_mangle)]
        pub extern "C" fn #symbol(#(#args: #types),*) #output {
            __glue::verify_abi_link();
            #callee(#(#args),*)
        }
    }
}

/// The statements that read the arguments, and the arguments for the call.
fn args(function: &RustFn, implementor: &TokenStream) -> (Vec<TokenStream>, Vec<TokenStream>) {
    let mode = function.mode;
    let mut read = Vec::new();
    let mut args = Vec::new();
    let mut slots = 0usize..;
    let mut next_arg = || {
        let slot = slots.next();
        quote! { __glue::arg(argv, #slot) }
    };

    if function.takes_self {
        let raw = next_arg();
        read.push(quote! {
            let this_arc: ::std::sync::Arc<#implementor> = __glue::share_rust_class(#raw);
        });
        args.push(quote! { &*this_arc });
    }
    match mode {
        CallMode::GcSync => args.push(quote! { &mut gc }),
        CallMode::GcAsync => args.push(quote! { &mut cx }),
        _ => {}
    }
    let params: Vec<TokenStream> = function.params.iter().map(|_| next_arg()).collect();
    for name in locals("ty_val_", function.type_params.len()) {
        let ty = root(mode, &StdTy::Type, &next_arg());
        read.push(quote! { let #name = #ty; });
        args.push(quote! { #name });
    }
    for ((name, raw), (_, ty)) in locals("val_", params.len())
        .iter()
        .zip(&params)
        .zip(&function.params)
    {
        let (value, arg) = match (mode, ty) {
            (CallMode::GcSync | CallMode::GcAsync, _) => {
                let value = root(mode, ty, raw);
                (quote! { let #name = #value; }, quote! { #name })
            }
            (CallMode::OwnedSync, StdTy::String) => (
                quote! { let #name: ::baml_native_rt::SmallStr = __glue::snapshot_small_str(#raw); },
                quote! { &*#name },
            ),
            (CallMode::OwnedSync, StdTy::Bytes) => (
                quote! { let #name: ::baml_native_rt::BytesLease = __glue::borrow_bytes(#raw); },
                quote! { &*#name },
            ),
            _ => {
                let value = from_raw(ty, &quote! { ctx }, raw);
                (quote! { let #name = #value; }, quote! { #name })
            }
        };
        read.push(value);
        args.push(arg);
    }
    (read, args)
}

/// Calls a function that returns a Rust value, and gives the value to BAML.
fn call_owned(function: &RustFn, call: &TokenStream) -> TokenStream {
    let throws = !matches!(function.throws, Throws::Never);
    if function.mode == CallMode::OwnedSync && !is_written_out(&function.return_ty) {
        let write = rust_ident(if throws {
            "write_owned_result"
        } else {
            "write_owned"
        });
        return quote! {
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                #call
            };
            __glue::#write(ctx, out, res);
        };
    }

    let future = quote! { async move { #call.await } };
    match (&function.return_ty, throws) {
        (StdTy::Class { symbol, .. }, true) if function.returns_self => {
            let symbol = rust_ident(symbol);
            quote! {
                unsafe extern "C" {
                    static #symbol: *const u8;
                }
                __glue::spawn_rust_class_async_result_by_class(ctx, #symbol, #future)
            }
        }
        (ty, true) if is_written_out(ty) => {
            let value = to_raw(ty, &quote! { __ctx }, &quote! { __val });
            quote! {
                __glue::spawn_owned_async_result_with(ctx, #future, |__ctx, __val| #value)
            }
        }
        (_, true) => quote! { __glue::spawn_owned_async_result(ctx, #future) },
        (ty, false) if !is_written_out(ty) => quote! { __glue::spawn_owned_async(ctx, #future) },
        (ty, _) => unimplemented!(
            "`rust function {}` returns {ty:?}, but is not async or does not throw",
            function.name
        ),
    }
}

/// An argument of a function that works with BAML objects.
fn root(mode: CallMode, ty: &StdTy, raw: &TokenStream) -> TokenStream {
    let is_async = mode.is_async();
    let function = match ty {
        StdTy::Type if is_async => return quote! { __glue::root_type_async(&cx, #raw) },
        StdTy::Type => return quote! { __glue::root_type(&gc, #raw) },
        StdTy::Option(inner) if !inner.is_plain_value() => "root_opt",
        StdTy::Option(_) => return quote! { __glue::take_owned(ctx, #raw) },
        _ if ty.is_plain_value() => return quote! { __glue::take_owned(ctx, #raw) },
        _ => "root",
    };
    if is_async {
        let function: Ident = rust_ident(&format!("{function}_async"));
        quote! { __glue::#function(&cx, #raw) }
    } else {
        let function = rust_ident(function);
        quote! { __glue::#function(&mut gc, #raw) }
    }
}

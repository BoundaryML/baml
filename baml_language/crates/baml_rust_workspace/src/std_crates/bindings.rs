//! `bindings.rs` of a standard library crate: everything in
//! `std_common_bindings`, and the traits that the crate implements.
//!
//! The traits are in the same modules as the types. A class with a trait gets a
//! module of its own for it, with the items of the class in the same place.

use std::collections::BTreeSet;

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};

use super::{
    Module,
    common::runtime_reexports,
    plan::{CallMode, Plan, RustFn, StdCrate, Throws, TraitOwner},
    types::{owned_ty, rooted_ty, signature},
};
use crate::ident::rust_ident;

#[derive(Default)]
struct Content<'a> {
    /// The types that are directly in this module.
    types: BTreeSet<&'a str>,
    functions: Option<(&'a TraitOwner, &'a [RustFn])>,
}

pub(super) fn emit(plan: &Plan, std_crate: &StdCrate) -> TokenStream {
    let mut root: Module<Content<'_>> = Module::default();
    for path in plan.types.keys() {
        root.at(&path.modules).types.insert(&path.name);
    }
    for (owner, functions) in &std_crate.traits {
        let mut module = owner.modules().to_vec();
        if let TraitOwner::Class { path, .. } = owner {
            module.push(path.name.clone());
        }
        root.at(&module).functions = Some((owner, functions));
    }

    let reexports = runtime_reexports(plan);
    let modules = root.emit(&quote! { ::std_common_bindings }, &emit_module);
    quote! {
        #[doc(hidden)]
        pub use ::std_common_bindings::__rt;

        pub use ::std_common_bindings::{
            #(#reexports,)*
            AsyncGcThrow, AsyncPanic, GcThrow, OwnedPanic, OwnedThrow, Panic
        };

        #modules
    }
}

fn emit_module(module: &Module<Content<'_>>, common: &TokenStream) -> TokenStream {
    let types = module
        .content
        .types
        .iter()
        .filter(|name| !module.modules.contains_key(**name))
        .map(|name| rust_ident(name));
    let functions = module.content.functions.map(|(owner, functions)| {
        let class = matches!(owner, TraitOwner::Class { .. }).then(|| {
            quote! { pub use #common::*; }
        });
        let errors = functions.iter().filter_map(error_enum);
        let trait_def = trait_def(owner, functions);
        quote! {
            #class
            #(#errors)*
            #trait_def
        }
    });
    quote! {
        #(pub use #common::#types;)*
        #functions
    }
}

fn trait_def(owner: &TraitOwner, functions: &[RustFn]) -> TokenStream {
    let bounds = matches!(owner, TraitOwner::Class { is_rust: true, .. }).then(|| {
        quote! {
            : ::core::marker::Sized + ::core::marker::Send + ::core::marker::Sync + 'static
        }
    });
    let signatures = functions
        .iter()
        .map(|function| signature(&bindings_root(), function));
    quote! {
        pub trait Rust #bounds {
            #(#signatures;)*
        }
    }
}

/// The enum with the errors of a function that throws several classes.
fn error_enum(function: &RustFn) -> Option<TokenStream> {
    let Throws::Many { enum_name, classes } = &function.throws else {
        return None;
    };
    let root = bindings_root();
    let mode = function.mode;
    let ident = rust_ident(enum_name);
    let lifetime = mode.is_gc().then(|| quote! { <'s> });
    let names: Vec<Ident> = classes.iter().map(|(name, _)| rust_ident(name)).collect();
    let types: Vec<TokenStream> = classes
        .iter()
        .map(|(_, ty)| {
            if mode.is_gc() {
                rooted_ty(&root, mode.is_async(), ty)
            } else {
                owned_ty(&root, ty)
            }
        })
        .collect();
    let panic = match mode {
        CallMode::GcSync => quote! { #root::Panic<'s> },
        CallMode::GcAsync => quote! { #root::AsyncPanic<'s> },
        _ => quote! { #root::OwnedPanic },
    };

    // Only a task that works with BAML objects also needs the operation.
    let is_async = mode == CallMode::GcAsync;
    let prefix = if is_async { "Async" } else { "" };
    let to_raw_trait = format_ident!("__{}ToRawVal", prefix);
    let throw_trait = format_ident!("__{}IntoThrownRawVal", prefix);
    let prefix = if is_async { "async_" } else { "" };
    let to_raw = format_ident!("{}to_raw", prefix);
    let into_thrown_raw = format_ident!("{}into_thrown_raw", prefix);
    let op_param = is_async.then(|| quote! { , op_ptr: *mut ::core::ffi::c_void });
    let op_arg = is_async.then(|| quote! { , op_ptr });
    let hidden_lifetime = mode.is_gc().then(|| quote! { <'_> });

    Some(quote! {
        #[derive(Debug)]
        pub enum #ident #lifetime {
            #(#names(#types),)*
            Panic(#panic),
        }

        #(
            impl #lifetime ::core::convert::From<#types> for #ident #lifetime {
                fn from(err: #types) -> Self {
                    Self::#names(err)
                }
            }
        )*
        impl #lifetime ::core::convert::From<#panic> for #ident #lifetime {
            fn from(panic: #panic) -> Self {
                Self::Panic(panic)
            }
        }

        unsafe impl ::baml_native_rt::__glue::#throw_trait for #ident #hidden_lifetime {
            unsafe fn #into_thrown_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx
                #op_param
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                match self {
                    #(
                        Self::#names(err) => (
                            unsafe { ::baml_native_rt::__glue::#to_raw_trait::#to_raw(err, ctx #op_arg) },
                            false,
                        ),
                    )*
                    Self::Panic(panic) => unsafe {
                        ::baml_native_rt::__glue::#throw_trait::#into_thrown_raw(panic, ctx #op_arg)
                    }
                }
            }
        }
    })
}

fn bindings_root() -> TokenStream {
    quote! { crate::bindings }
}

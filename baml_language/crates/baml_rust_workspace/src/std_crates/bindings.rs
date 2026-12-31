//! `bindings.rs` of a standard library crate: everything in
//! `std_common_bindings`, and the traits that the crate implements.
//!
//! The traits are in the same modules as the types. A class with a trait gets a
//! module of its own for it, with the items of the class in the same place.

use proc_macro2::{Ident, TokenStream};
use quote::quote;

use super::{
    Module,
    plan::{CallMode, Plan, RustFn, StdCrate, Throws, TraitOwner},
    types::{owned_ty, rooted_ty, rust_class, signature, type_path},
};
use crate::ident::rust_ident;

#[derive(Default)]
struct Content<'a> {
    /// Whether `std_common_bindings` has this module.
    is_common: bool,
    functions: Option<(&'a TraitOwner, &'a [RustFn])>,
}

pub(super) fn emit(plan: &Plan, std_crate: &StdCrate) -> TokenStream {
    let mut root: Module<Content<'_>> = Module::default();
    for (owner, functions) in &std_crate.traits {
        let mut module = owner.modules().to_vec();
        if let TraitOwner::Class { path, .. } = owner {
            module.push(path.name.clone());
        }
        for end in 0..=module.len() {
            root.at(&module[..end]).is_common = is_common(plan, &module[..end]);
        }
        root.at(&module).functions = Some((owner, functions));
    }
    let modules = root.emit(&quote! { ::std_common_bindings }, &emit_module);
    let classes = std_crate.rust_classes.iter().map(rust_class);
    let markers = std_crate
        .rust_classes
        .iter()
        .map(|path| type_path(&bindings_root(), path));
    quote! {
        #modules
        #(
            impl ::baml_native_rt::RustClassBacking for #classes {
                type Marker = #markers::Instance;
            }
        )*
    }
}

/// Whether there is a type in `module`, or a class that is the module.
fn is_common(plan: &Plan, module: &[String]) -> bool {
    plan.types.keys().any(|path| {
        path.modules.starts_with(module)
            || module
                .split_last()
                .is_some_and(|(name, parents)| *name == path.name && parents == path.modules)
    })
}

/// A module that is here hides the one that the glob import has, so it gets
/// everything of that one too.
fn emit_module(module: &Module<Content<'_>>, common: &TokenStream) -> TokenStream {
    let reexport = module
        .content
        .is_common
        .then(|| quote! { pub use #common::*; });
    let items = module.content.functions.map(|(owner, functions)| {
        let errors = functions.iter().filter_map(error_enum);
        let trait_def = trait_def(owner, functions);
        quote! {
            #(#errors)*
            #trait_def
        }
    });
    quote! {
        #reexport
        #items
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

    let is_async = (mode == CallMode::GcAsync).then(|| quote! { async });
    Some(quote! {
        #[derive(Debug)]
        pub enum #ident #lifetime {
            Panic(#panic),
            #(#names(#types),)*
        }
        ::baml_native_rt::__std_errors!(
            #is_async #ident #lifetime,
            [Panic as #panic, #(#names as #types),*]
        );
    })
}

fn bindings_root() -> TokenStream {
    quote! { crate::bindings }
}

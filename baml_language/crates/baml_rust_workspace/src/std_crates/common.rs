//! `std_common_bindings`: the types of the standard library, and the errors and
//! panics of its functions.

use std::collections::BTreeSet;

use proc_macro2::{Ident, TokenStream};
use quote::quote;

use super::{
    Module,
    marshal::{from_raw, is_written_out, to_raw},
    plan::{Plan, StdTy, TypeDef, TypePath},
    types::{locals, owned_ty, rooted_ty, type_path},
};
use crate::ident::rust_ident;

const RUNTIME_REEXPORTS: &[&str] = &[
    "Any",
    "Array",
    "ArrayBuilder",
    "AsyncCx",
    "AsyncGc",
    "AsyncRoot",
    "AsyncThrown",
    "AsyncType",
    "BigInt",
    "Bigint",
    "Bytes",
    "BytesLease",
    "FromBaml",
    "Func",
    "Gc",
    "Map",
    "MapBuilder",
    "Ref",
    "Root",
    "RustClassBacking",
    "SmallStr",
    "Str",
    "Thrown",
    "ToBaml",
    "Type",
    "ValueKind",
];

/// The names of `baml_native_rt` that no type of the standard library has.
fn runtime_reexports(plan: &Plan) -> impl Iterator<Item = Ident> {
    let taken: BTreeSet<&str> = plan
        .types
        .keys()
        .filter(|path| path.modules.is_empty())
        .map(|path| path.name.as_str())
        .collect();
    RUNTIME_REEXPORTS
        .iter()
        .filter(move |name| !taken.contains(**name))
        .map(|name| rust_ident(name))
}

pub(super) fn emit(plan: &Plan) -> TokenStream {
    let reexports = runtime_reexports(plan);
    let panics = panic_enums(plan);
    let throws = throw_enums();

    let mut root: Module<Vec<TokenStream>> = Module::default();
    for (path, def) in &plan.types {
        root.at(&path.modules).push(type_def(path, def));
    }
    let types = root.emit(&quote! { crate }, &|module, _| {
        let types = &module.content;
        quote! { #(#types)* }
    });

    quote! {
        #[doc(hidden)]
        pub use ::baml_native_rt as __rt;

        pub use ::baml_native_rt::{#(#reexports),*};

        #panics
        #throws
        #types
    }
}

fn panic_enums(plan: &Plan) -> TokenStream {
    let krate = quote! { crate };
    let mut names = Vec::new();
    let mut paths = Vec::new();
    let mut owned_names = Vec::new();
    let mut owned_paths = Vec::new();
    for (path, def) in &plan.types {
        let TypeDef::Class {
            is_panic: true,
            is_owned,
            ..
        } = def
        else {
            continue;
        };
        names.push(rust_ident(&path.name));
        paths.push(type_path(&krate, path));
        if *is_owned {
            owned_names.push(rust_ident(&path.name));
            owned_paths.push(type_path(&krate, path));
        }
    }

    quote! {
        #[derive(Debug)]
        pub enum Panic<'s> {
            #(#names(::baml_native_rt::Root<'s, #paths::Instance>),)*
        }
        ::baml_native_rt::__std_throws!(Panic<'_>, true, [#(#names),*]);

        #[derive(Debug)]
        pub enum AsyncPanic<'s> {
            #(#names(::baml_native_rt::AsyncRoot<'s, #paths::Instance>),)*
        }
        ::baml_native_rt::__std_throws!(async AsyncPanic<'_>, true, [#(#names),*]);

        #[derive(Debug)]
        pub enum OwnedPanic {
            #(#owned_names(#owned_paths::Owned),)*
        }
        ::baml_native_rt::__std_throws!(OwnedPanic, true, [#(#owned_names),*]);
    }
}

fn throw_enums() -> TokenStream {
    quote! {
        #[derive(Debug)]
        pub enum OwnedThrow<E> {
            Error(E),
            Panic(OwnedPanic),
        }
        ::baml_native_rt::__std_throw_enum!(
            [] OwnedThrow, OwnedPanic, __IntoThrownRawVal::into_thrown_raw
        );

        #[derive(Debug)]
        pub enum GcThrow<'s, E> {
            Error(E),
            Panic(Panic<'s>),
        }
        ::baml_native_rt::__std_throw_enum!(
            ['s] GcThrow, Panic<'s>, __IntoThrownRawVal::into_thrown_raw
        );

        #[derive(Debug)]
        pub enum AsyncGcThrow<'s, E> {
            Error(E),
            Panic(AsyncPanic<'s>),
        }
        ::baml_native_rt::__std_throw_enum!(
            ['s] AsyncGcThrow, AsyncPanic<'s>, __AsyncIntoThrownRawVal::async_into_thrown_raw, op_ptr
        );
    }
}

fn type_def(path: &TypePath, def: &TypeDef) -> TokenStream {
    match def {
        TypeDef::Class {
            symbol,
            is_rust,
            fields,
            is_owned,
            ..
        } => {
            let module = rust_ident(&path.name);
            let symbol = rust_ident(symbol);
            let owned = fields
                .as_ref()
                .filter(|_| *is_owned)
                .map(|fields| owned_struct(&symbol, fields));
            let alloc = fields.as_ref().map(|fields| alloc_fn(&symbol, fields));
            let instance =
                is_rust.then(|| quote! { ::baml_native_rt::__std_rust_class!(#symbol); });
            quote! {
                pub mod #module {
                    pub struct Instance;
                    ::baml_native_rt::__std_class!(#symbol);

                    #owned
                    #alloc
                    #instance
                }
            }
        }
        TypeDef::Enum {
            symbol,
            name,
            variants,
        } => baml_enum(path, symbol, name, variants),
        TypeDef::Literals { variants } => literals_enum(path, variants),
    }
}

fn owned_struct(symbol: &Ident, fields: &[(String, StdTy)]) -> TokenStream {
    let krate = quote! { crate };
    let names: Vec<Ident> = fields.iter().map(|(name, _)| rust_ident(name)).collect();
    let types = fields.iter().map(|(_, ty)| owned_ty(&krate, ty));
    let impls = if fields.iter().any(|(_, ty)| is_written_out(ty)) {
        written_out_impls(symbol, fields, &names)
    } else {
        quote! { ::baml_native_rt::__std_owned!(#symbol, [#(#names),*]); }
    };
    quote! {
        #[derive(Debug, Clone)]
        pub struct Owned {
            #(pub #names: #types,)*
        }
        #impls
    }
}

/// `__std_owned!`, for a class with a field that `baml_native_rt` cannot
/// convert by itself.
fn written_out_impls(symbol: &Ident, fields: &[(String, StdTy)], names: &[Ident]) -> TokenStream {
    let ctx = quote! { ctx };
    let read = fields.iter().enumerate().map(|(index, (_, ty))| {
        let raw = quote! { unsafe { ::baml_native_rt::__glue::instance_get_field(raw, #index) } };
        from_raw(ty, &ctx, &raw)
    });
    let write = fields
        .iter()
        .zip(names)
        .map(|((_, ty), name)| to_raw(ty, &ctx, &quote! { self.#name }));
    let slots = locals("__s", fields.len());
    quote! {
        ::baml_native_rt::__std_value!(Owned, Instance);

        unsafe impl ::baml_native_rt::__glue::__FromRawVal for Owned {
            unsafe fn from_raw(
                ctx: *mut ::baml_native_rt::BamlCtx,
                raw: ::baml_native_rt::__glue::RawVal,
            ) -> Self {
                Self {
                    #(#names: #read,)*
                }
            }
        }

        unsafe impl<__C: ::baml_native_rt::__glue::__BamlCtxMarker>
            ::baml_native_rt::__glue::__ToRawVal<__C> for Owned
        {
            #[inline]
            unsafe fn to_raw(
                self,
                ctx: *mut __C,
            ) -> ::baml_native_rt::__glue::RawVal {
                let ctx = <__C as ::baml_native_rt::__glue::__BamlCtxMarker>::as_baml_ctx_ptr(ctx);
                // Each field is a root until all are done, because making the
                // next one can move it.
                let _root_guard = unsafe { ::baml_native_rt::__glue::RootMarkGuard::enter(ctx) };
                #(
                    let __v = #write;
                    let #slots = unsafe { ::baml_native_rt::__glue::push_root_raw(ctx, __v) };
                )*
                let __fields = [#(unsafe { ::baml_native_rt::__glue::get_root_raw(ctx, #slots) }),*];
                unsafe {
                    ::baml_native_rt::__glue::alloc_instance_by_class(
                        ctx,
                        ::baml_native_rt::__baml_symbol!(#symbol),
                        &__fields,
                    )
                }
            }

            #[inline]
            unsafe fn baml_type(
                ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> ::baml_native_rt::__glue::RawVal {
                unsafe {
                    ::baml_native_rt::__glue::type_class(ctx, ::baml_native_rt::__baml_symbol!(#symbol))
                }
            }
        }
    }
}

fn alloc_fn(symbol: &Ident, fields: &[(String, StdTy)]) -> TokenStream {
    let names: Vec<Ident> = fields.iter().map(|(name, _)| rust_ident(name)).collect();
    let types = fields
        .iter()
        .map(|(_, ty)| rooted_ty(&quote! { crate }, false, ty));
    quote! {
        #[inline]
        pub fn alloc<'s, __G: ::core::convert::AsMut<::baml_native_rt::Gc<'s>>>(
            __gc: &mut __G,
            #(#names: #types,)*
        ) -> ::baml_native_rt::Root<'s, Instance> {
            ::baml_native_rt::__std_alloc!(__gc, #symbol, [#(#names),*])
        }
    }
}

fn baml_enum(path: &TypePath, symbol: &str, name: &str, variants: &[String]) -> TokenStream {
    let ident = rust_ident(&path.name);
    let symbol = rust_ident(symbol);
    let variants: Vec<Ident> = variants.iter().map(|variant| rust_ident(variant)).collect();
    quote! {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(i64)]
        pub enum #ident {
            #(#variants,)*
        }
        ::baml_native_rt::__std_enum!(#ident, #name, #symbol, [#(#variants),*]);
    }
}

fn literals_enum(path: &TypePath, variants: &[(String, String)]) -> TokenStream {
    let ident = rust_ident(&path.name);
    let name = path.to_string();
    let literals: Vec<&String> = variants.iter().map(|(_, literal)| literal).collect();
    let variants: Vec<Ident> = variants.iter().map(|(name, _)| rust_ident(name)).collect();
    quote! {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #ident {
            #(#variants,)*
        }
        ::baml_native_rt::__std_literals!(#ident, #name, [#(#variants = #literals),*]);
    }
}

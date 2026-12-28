//! `std_common_bindings`: the types of the standard library, and the errors and
//! panics of its functions.

use std::collections::BTreeSet;

use proc_macro2::{Ident, TokenStream};
use quote::quote;

use super::{
    Module,
    marshal::{from_raw, to_raw},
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
pub(super) fn runtime_reexports(plan: &Plan) -> impl Iterator<Item = Ident> {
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
    let conversions = throw_conversions(plan);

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
        #conversions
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

    let into_thrown = |target: TokenStream, names: &[Ident]| {
        quote! {
            unsafe impl<__C: ::baml_native_rt::__glue::__BamlCtxMarker>
                ::baml_native_rt::__glue::__IntoThrownRawVal<__C> for #target
            {
                unsafe fn into_thrown_raw(
                    self,
                    ctx: *mut __C,
                ) -> (::baml_native_rt::__glue::RawVal, bool) {
                    let ctx = <__C as ::baml_native_rt::__glue::__BamlCtxMarker>::as_baml_ctx_ptr(ctx);
                    match self {
                        #(Self::#names(v) => (unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(v, ctx) }, true),)*
                    }
                }
            }
        }
    };
    let panic_into_thrown = into_thrown(quote! { Panic<'_> }, &names);
    let owned_panic_into_thrown = into_thrown(quote! { OwnedPanic }, &owned_names);

    quote! {
        #[derive(Debug)]
        pub enum Panic<'s> {
            #(#names(::baml_native_rt::Root<'s, #paths::Instance>),)*
        }

        #panic_into_thrown

        #[derive(Debug)]
        pub enum AsyncPanic<'s> {
            #(#names(::baml_native_rt::AsyncRoot<'s, #paths::Instance>),)*
        }

        unsafe impl ::baml_native_rt::__glue::__AsyncIntoThrownRawVal for AsyncPanic<'_> {
            unsafe fn async_into_thrown_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx,
                op_ptr: *mut ::core::ffi::c_void,
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                match self {
                    #(Self::#names(v) => (
                        unsafe { ::baml_native_rt::__glue::__AsyncToRawVal::async_to_raw(v, ctx, op_ptr) },
                        true,
                    ),)*
                }
            }
        }

        #[derive(Debug)]
        pub enum OwnedPanic {
            #(#owned_names(#owned_paths::Owned),)*
        }

        #owned_panic_into_thrown
    }
}

fn throw_enums() -> TokenStream {
    quote! {
        #[derive(Debug)]
        pub enum OwnedThrow<E> {
            Error(E),
            Panic(OwnedPanic),
        }

        impl<E> ::core::convert::From<OwnedPanic> for OwnedThrow<E> {
            fn from(panic: OwnedPanic) -> Self {
                Self::Panic(panic)
            }
        }

        unsafe impl<E: ::baml_native_rt::__glue::__IntoThrownRawVal>
            ::baml_native_rt::__glue::__IntoThrownRawVal for OwnedThrow<E>
        {
            unsafe fn into_thrown_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                match self {
                    Self::Error(err) => unsafe { err.into_thrown_raw(ctx) },
                    Self::Panic(panic) => unsafe { panic.into_thrown_raw(ctx) },
                }
            }
        }

        #[derive(Debug)]
        pub enum GcThrow<'s, E> {
            Error(E),
            Panic(Panic<'s>),
        }

        impl<'s, E> ::core::convert::From<Panic<'s>> for GcThrow<'s, E> {
            fn from(panic: Panic<'s>) -> Self {
                Self::Panic(panic)
            }
        }

        unsafe impl<'s, E: ::baml_native_rt::__glue::__IntoThrownRawVal>
            ::baml_native_rt::__glue::__IntoThrownRawVal for GcThrow<'s, E>
        {
            unsafe fn into_thrown_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                match self {
                    Self::Error(err) => unsafe { err.into_thrown_raw(ctx) },
                    Self::Panic(panic) => unsafe { panic.into_thrown_raw(ctx) },
                }
            }
        }

        #[derive(Debug)]
        pub enum AsyncGcThrow<'s, E> {
            Error(E),
            Panic(AsyncPanic<'s>),
        }

        impl<'s, E> ::core::convert::From<AsyncPanic<'s>> for AsyncGcThrow<'s, E> {
            fn from(panic: AsyncPanic<'s>) -> Self {
                Self::Panic(panic)
            }
        }

        unsafe impl<'s, E: ::baml_native_rt::__glue::__AsyncIntoThrownRawVal>
            ::baml_native_rt::__glue::__AsyncIntoThrownRawVal for AsyncGcThrow<'s, E>
        {
            unsafe fn async_into_thrown_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx,
                op_ptr: *mut ::core::ffi::c_void,
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                match self {
                    Self::Error(err) => unsafe { err.async_into_thrown_raw(ctx, op_ptr) },
                    Self::Panic(panic) => unsafe { panic.async_into_thrown_raw(ctx, op_ptr) },
                }
            }
        }
    }
}

/// `From<E>` for each thing that can be thrown, so that `?` works on it.
fn throw_conversions(plan: &Plan) -> TokenStream {
    let owned = |error: TokenStream| {
        quote! {
            impl ::core::convert::From<#error> for OwnedThrow<#error> {
                fn from(err: #error) -> Self {
                    Self::Error(err)
                }
            }
        }
    };
    let rooted = |throw: &str, error: TokenStream| {
        let throw = rust_ident(throw);
        quote! {
            impl<'s> ::core::convert::From<#error> for #throw<'s, #error> {
                fn from(err: #error) -> Self {
                    Self::Error(err)
                }
            }
        }
    };
    let gc = |error| rooted("GcThrow", error);
    let async_gc = |error| rooted("AsyncGcThrow", error);

    let scalars = [
        quote! { i64 },
        quote! { f64 },
        quote! { bool },
        quote! { () },
    ];
    let markers = [quote! { Str }, quote! { Bytes }, quote! { Bigint }];

    let mut impls: Vec<TokenStream> = Vec::new();
    impls.extend(scalars.iter().cloned().map(owned));
    impls.push(owned(quote! { ::std::string::String }));
    impls.push(owned(quote! { ::std::vec::Vec<u8> }));
    impls.push(owned(quote! { ::baml_native_rt::BigInt }));
    impls.extend(scalars.iter().cloned().map(gc));
    impls.extend(
        markers
            .iter()
            .map(|marker| gc(quote! { ::baml_native_rt::Root<'s, ::baml_native_rt::#marker> })),
    );
    impls.extend(scalars.iter().cloned().map(async_gc));
    impls.extend(markers.iter().map(|marker| {
        async_gc(quote! { ::baml_native_rt::AsyncRoot<'s, ::baml_native_rt::#marker> })
    }));
    for (path, def) in &plan.types {
        let ty = type_path(&quote! { crate }, path);
        match def {
            TypeDef::Class { is_owned, .. } => {
                if *is_owned {
                    impls.push(owned(quote! { #ty::Owned }));
                }
                impls.push(gc(quote! { ::baml_native_rt::Root<'s, #ty::Instance> }));
                impls.push(async_gc(
                    quote! { ::baml_native_rt::AsyncRoot<'s, #ty::Instance> },
                ));
            }
            TypeDef::Enum { .. } | TypeDef::Literals { .. } => {
                impls.extend([owned(ty.clone()), gc(ty.clone()), async_gc(ty)]);
            }
        }
    }
    quote! { #(#impls)* }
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
            let instance = is_rust.then(|| instance_fn(&symbol));
            quote! {
                pub mod #module {
                    pub struct Instance;

                    unsafe impl ::baml_native_rt::__glue::__BamlMarkerType for Instance {
                        #[inline]
                        unsafe fn marker_baml_type(
                            ctx: *mut ::baml_native_rt::BamlCtx,
                        ) -> ::baml_native_rt::__glue::RawVal {
                            unsafe extern "C" {
                                static #symbol: *const u8;
                            }
                            unsafe { ::baml_native_rt::__glue::type_class(ctx, #symbol) }
                        }
                    }

                    #owned

                    #[inline]
                    pub fn downcast<'a, __R: ::core::convert::Into<::baml_native_rt::Ref<'a, ::baml_native_rt::Any>>>(
                        val: __R,
                    ) -> ::core::option::Option<::baml_native_rt::Ref<'a, Instance>> {
                        unsafe extern "C" {
                            static #symbol: *const u8;
                        }
                        unsafe {
                            ::baml_native_rt::__glue::downcast_instance::<Instance>(
                                val.into(),
                                #symbol,
                            )
                        }
                    }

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
    let ctx = quote! { ctx };
    let read = fields.iter().enumerate().map(|(index, (_, ty))| {
        let raw = quote! { unsafe { ::baml_native_rt::__glue::instance_get_field(raw, #index) } };
        from_raw(ty, &ctx, &raw)
    });
    let write = fields
        .iter()
        .zip(&names)
        .map(|((_, ty), name)| to_raw(ty, &ctx, &quote! { self.#name }));
    let object = new_object(symbol, &ctx, write);
    let throw = into_thrown_impl(&rust_ident("Owned"));

    quote! {
        #[derive(Debug, Clone)]
        pub struct Owned {
            #(pub #names: #types,)*
        }

        impl ::baml_native_rt::__glue::__BamlOwned for Owned {
            type Marker = Instance;
        }
        impl ::baml_native_rt::__glue::__BamlFromOwned for Owned {
            type Marker = Instance;
        }

        unsafe impl ::baml_native_rt::__glue::__FromRawVal for Owned {
            unsafe fn from_raw(
                ctx: *mut ::baml_native_rt::BamlCtx,
                raw: ::baml_native_rt::__glue::RawVal,
            ) -> Self {
                let _ = (ctx, raw);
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
                unsafe extern "C" {
                    static #symbol: *const u8;
                }
                #object
            }

            #[inline]
            unsafe fn baml_type(
                ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> ::baml_native_rt::__glue::RawVal {
                unsafe extern "C" {
                    static #symbol: *const u8;
                }
                unsafe { ::baml_native_rt::__glue::type_class(ctx, #symbol) }
            }
        }

        #throw
    }
}

/// Makes an object from its fields. Each field is a root until all are done,
/// because making the next one can move it.
fn new_object(
    symbol: &Ident,
    ctx: &TokenStream,
    fields: impl ExactSizeIterator<Item = TokenStream>,
) -> TokenStream {
    if fields.len() == 0 {
        return quote! {
            unsafe {
                ::baml_native_rt::__glue::alloc_instance_by_class(
                    #ctx,
                    #symbol,
                    &[],
                )
            }
        };
    }
    let slots = locals("__s", fields.len());
    quote! {
        let _root_guard = unsafe { ::baml_native_rt::__glue::RootMarkGuard::enter(#ctx) };
        #(
            let __v = #fields;
            let #slots = unsafe { ::baml_native_rt::__glue::push_root_raw(#ctx, __v) };
        )*
        let __fields = [#(unsafe { ::baml_native_rt::__glue::get_root_raw(#ctx, #slots) }),*];
        unsafe {
            ::baml_native_rt::__glue::alloc_instance_by_class(
                #ctx,
                #symbol,
                &__fields,
            )
        }
    }
}

fn alloc_fn(symbol: &Ident, fields: &[(String, StdTy)]) -> TokenStream {
    let names: Vec<Ident> = fields.iter().map(|(name, _)| rust_ident(name)).collect();
    let types = fields
        .iter()
        .map(|(_, ty)| rooted_ty(&quote! { crate }, false, ty));
    let body = if fields.is_empty() {
        quote! {
            unsafe {
                ::baml_native_rt::__glue::alloc_instance_rooted_by_class(
                    __gc.as_mut(),
                    #symbol,
                    &[],
                )
            }
        }
    } else {
        let write = names.iter().map(|name| {
            quote! { unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(#name, __ctx) } }
        });
        let object = new_object(symbol, &quote! { __ctx }, write);
        quote! {
            let __gc = __gc.as_mut();
            let __ctx = unsafe { ::baml_native_rt::__glue::gc_ctx_ptr(__gc) };
            let __out = {
                #object
            };
            unsafe {
                ::baml_native_rt::__glue::push_typed_root_unchecked(__gc, __out)
            }
        }
    };
    quote! {
        #[inline]
        pub fn alloc<'s, __G: ::core::convert::AsMut<::baml_native_rt::Gc<'s>>>(
            __gc: &mut __G,
            #(#names: #types,)*
        ) -> ::baml_native_rt::Root<'s, Instance> {
            unsafe extern "C" {
                static #symbol: *const u8;
            }
            #body
        }
    }
}

/// `instance` (shared handle) and `instance_cloneable` (`baml.deep_copy`-forking handle),
/// which make a BAML object of a `rust class`.
fn instance_fn(symbol: &Ident) -> TokenStream {
    quote! {
        #[inline]
        pub fn instance<
            's,
            __G: ::core::convert::AsMut<::baml_native_rt::Gc<'s>>,
            T: ::baml_native_rt::RustClassBacking<Marker = Instance>,
        >(
            gc: &mut __G,
            value: T,
        ) -> ::baml_native_rt::Root<'s, Instance> {
            unsafe extern "C" {
                static #symbol: *const u8;
            }
            unsafe {
                ::baml_native_rt::__glue::alloc_rust_instance_by_class(
                    gc.as_mut(),
                    #symbol,
                    value,
                )
            }
        }

        #[inline]
        pub fn instance_cloneable<
            's,
            __G: ::core::convert::AsMut<::baml_native_rt::Gc<'s>>,
            T: ::baml_native_rt::RustClassBacking<Marker = Instance> + ::core::clone::Clone,
        >(
            gc: &mut __G,
            value: T,
        ) -> ::baml_native_rt::Root<'s, Instance> {
            unsafe extern "C" {
                static #symbol: *const u8;
            }
            unsafe {
                ::baml_native_rt::__glue::alloc_cloneable_rust_instance_by_class(
                    gc.as_mut(),
                    #symbol,
                    value,
                )
            }
        }

        #[inline]
        pub fn instance_eq<
            's,
            __G: ::core::convert::AsMut<::baml_native_rt::Gc<'s>>,
            T: ::baml_native_rt::RustClassBacking<Marker = Instance>
                + ::core::cmp::PartialEq
                + ::core::hash::Hash,
        >(
            gc: &mut __G,
            value: T,
        ) -> ::baml_native_rt::Root<'s, Instance> {
            unsafe extern "C" {
                static #symbol: *const u8;
            }
            unsafe {
                ::baml_native_rt::__glue::alloc_eq_rust_instance_by_class(
                    gc.as_mut(),
                    #symbol,
                    value,
                )
            }
        }
    }
}

fn baml_enum(path: &TypePath, symbol: &str, name: &str, variants: &[String]) -> TokenStream {
    let ident = rust_ident(&path.name);
    let symbol = rust_ident(symbol);
    let variants: Vec<Ident> = variants.iter().map(|variant| rust_ident(variant)).collect();
    let discriminants = 0i64..;
    let markers = self_markers(&ident);
    let throw = into_thrown_impl(&ident);
    let async_throw = async_impls(&ident);
    quote! {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(i64)]
        pub enum #ident {
            #(#variants,)*
        }

        #markers

        unsafe impl ::baml_native_rt::__glue::__FromRawVal for #ident {
            unsafe fn from_raw(
                _ctx: *mut ::baml_native_rt::BamlCtx,
                raw: ::baml_native_rt::__glue::RawVal,
            ) -> Self {
                match unsafe { ::baml_native_rt::__glue::enum_discriminant(raw) } {
                    #(#discriminants => Self::#variants,)*
                    other => panic!("invalid enum discriminant {other} for {}", #name),
                }
            }
        }

        unsafe impl<__C: ::baml_native_rt::__glue::__BamlCtxMarker>
            ::baml_native_rt::__glue::__ToRawVal<__C> for #ident
        {
            #[inline]
            unsafe fn to_raw(
                self,
                _ctx: *mut __C,
            ) -> ::baml_native_rt::__glue::RawVal {
                unsafe extern "C" {
                    static #symbol: *const u8;
                }
                unsafe {
                    ::baml_native_rt::__glue::alloc_enum_by_ptr(
                        #symbol,
                        self as i64,
                    )
                }
            }

            #[inline]
            unsafe fn baml_type(
                ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> ::baml_native_rt::__glue::RawVal {
                unsafe extern "C" {
                    static #symbol: *const u8;
                }
                unsafe { ::baml_native_rt::__glue::type_enum(ctx, #symbol) }
            }
        }

        unsafe impl ::baml_native_rt::__glue::__BamlMarkerType for #ident {
            #[inline]
            unsafe fn marker_baml_type(
                ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> ::baml_native_rt::__glue::RawVal {
                unsafe extern "C" {
                    static #symbol: *const u8;
                }
                unsafe { ::baml_native_rt::__glue::type_enum(ctx, #symbol) }
            }
        }

        #throw
        #async_throw
    }
}

fn literals_enum(path: &TypePath, variants: &[(String, String)]) -> TokenStream {
    let ident = rust_ident(&path.name);
    let name = path.to_string();
    let literals: Vec<&String> = variants.iter().map(|(_, literal)| literal).collect();
    let variants: Vec<Ident> = variants.iter().map(|(name, _)| rust_ident(name)).collect();
    let markers = self_markers(&ident);
    let throw = into_thrown_impl(&ident);
    let async_throw = async_impls(&ident);
    quote! {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #ident {
            #(#variants,)*
        }

        impl #ident {
            #[inline]
            pub const fn as_str(self) -> &'static str {
                match self {
                    #(Self::#variants => #literals,)*
                }
            }
        }

        #markers

        unsafe impl ::baml_native_rt::__glue::__FromRawVal for #ident {
            unsafe fn from_raw(
                _ctx: *mut ::baml_native_rt::BamlCtx,
                raw: ::baml_native_rt::__glue::RawVal,
            ) -> Self {
                match unsafe { ::baml_native_rt::__glue::borrow_str(raw) } {
                    #(#literals => Self::#variants,)*
                    other => panic!("invalid literal value {other:?} for {}", #name),
                }
            }
        }

        unsafe impl<__C: ::baml_native_rt::__glue::__BamlCtxMarker>
            ::baml_native_rt::__glue::__ToRawVal<__C> for #ident
        {
            #[inline]
            unsafe fn to_raw(self, ctx: *mut __C) -> ::baml_native_rt::__glue::RawVal {
                let ctx = <__C as ::baml_native_rt::__glue::__BamlCtxMarker>::as_baml_ctx_ptr(ctx);
                let _ = ctx;
                match self {
                    #(Self::#variants => unsafe { <&str as ::baml_native_rt::__glue::__ToRawVal>::to_raw(#literals, ctx) },)*
                }
            }
        }

        unsafe impl ::baml_native_rt::__glue::__BamlMarkerType for #ident {
            #[inline]
            unsafe fn marker_baml_type(
                _ctx: *mut ::baml_native_rt::BamlCtx,
            ) -> ::baml_native_rt::__glue::RawVal {
                ::baml_native_rt::__glue::RawVal::NULL
            }
        }

        #throw
        #async_throw
    }
}

fn self_markers(ident: &Ident) -> TokenStream {
    quote! {
        impl ::baml_native_rt::__glue::__BamlOwned for #ident {
            type Marker = Self;
        }
        impl ::baml_native_rt::__glue::__BamlFromOwned for #ident {
            type Marker = Self;
        }
    }
}

fn into_thrown_impl(ty: &Ident) -> TokenStream {
    quote! {
        unsafe impl<__C: ::baml_native_rt::__glue::__BamlCtxMarker>
            ::baml_native_rt::__glue::__IntoThrownRawVal<__C> for #ty
        {
            #[inline]
            unsafe fn into_thrown_raw(
                self,
                ctx: *mut __C,
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                let ctx = <__C as ::baml_native_rt::__glue::__BamlCtxMarker>::as_baml_ctx_ptr(ctx);
                (unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(self, ctx) }, false)
            }
        }
    }
}

/// For the enums, which are also used as they are in async functions.
fn async_impls(ident: &Ident) -> TokenStream {
    quote! {
        unsafe impl ::baml_native_rt::__glue::__AsyncToRawVal for #ident {
            #[inline]
            unsafe fn async_to_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx,
                _op_ptr: *mut ::core::ffi::c_void,
            ) -> ::baml_native_rt::__glue::RawVal {
                unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(self, ctx) }
            }
        }

        unsafe impl ::baml_native_rt::__glue::__AsyncIntoThrownRawVal for #ident {
            #[inline]
            unsafe fn async_into_thrown_raw(
                self,
                ctx: *mut ::baml_native_rt::BamlCtx,
                _op_ptr: *mut ::core::ffi::c_void,
            ) -> (::baml_native_rt::__glue::RawVal, bool) {
                (unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(self, ctx) }, false)
            }
        }
    }
}

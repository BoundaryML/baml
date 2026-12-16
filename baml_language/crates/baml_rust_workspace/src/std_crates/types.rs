//! How BAML types are written in the generated Rust code.
//!
//! `root` is the module with the types: `crate` in `std_common_bindings`, and
//! `crate::bindings` in the other crates. A `rust class` is always written as
//! `crate::...`, because only its own crate uses it as a Rust value.

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};

use super::plan::{CallMode, RustFn, StdTy, Throws, TypePath};
use crate::ident::rust_ident;

/// A type of `baml_native_rt`.
fn runtime_ty(root: &TokenStream, name: &str) -> TokenStream {
    let ident = rust_ident(name);
    quote! { #root::__rt::#ident }
}

/// `root::net::Socket`, for the class or enum `Socket` in `net`.
pub(super) fn type_path(root: &TokenStream, path: &TypePath) -> TokenStream {
    let modules = path.modules.iter().map(|module| rust_ident(module));
    let name = rust_ident(&path.name);
    quote! { #root #(::#modules)* ::#name }
}

pub(super) fn rust_class(path: &TypePath) -> TokenStream {
    type_path(&quote! { crate }, path)
}

/// The type of a Rust value that does not refer to BAML objects.
pub(super) fn owned_ty(root: &TokenStream, ty: &StdTy) -> TokenStream {
    let inner = |ty| owned_ty(root, ty);
    match ty {
        StdTy::String => quote! { ::std::string::String },
        StdTy::Bytes => quote! { ::std::vec::Vec<u8> },
        StdTy::Bigint => runtime_ty(root, "BigInt"),
        StdTy::Class {
            path,
            is_rust: true,
            ..
        } => rust_class(path),
        StdTy::Class { path, .. } => {
            let class = type_path(root, path);
            quote! { #class::Owned }
        }
        StdTy::List(element) => {
            let element = inner(element);
            quote! { ::std::vec::Vec<#element> }
        }
        StdTy::Map(key, value) => {
            let (key, value) = (inner(key), inner(value));
            quote! { ::std::vec::Vec<(#key, #value)> }
        }
        StdTy::Tuple(elements) => tuple(elements.iter().map(inner)),
        StdTy::Option(ty) => {
            let ty = inner(ty);
            quote! { ::core::option::Option<#ty> }
        }
        StdTy::Type | StdTy::Func { .. } | StdTy::Any => {
            unreachable!("{ty:?} is not an owned type")
        }
        _ => marker_ty(root, ty),
    }
}

/// The type of a parameter of a function that does not work with BAML objects.
fn param_ty(root: &TokenStream, mode: CallMode, ty: &StdTy) -> TokenStream {
    match ty {
        StdTy::String if mode == CallMode::OwnedSync => quote! { &str },
        StdTy::Bytes if mode == CallMode::OwnedSync => quote! { &[u8] },
        // An async function can outlive its arguments, so it cannot borrow them.
        _ => owned_ty(root, ty),
    }
}

/// `M` of `Root<'s, M>` and `Array<M>`: which BAML type an object has.
fn marker_ty(root: &TokenStream, ty: &StdTy) -> TokenStream {
    match ty {
        StdTy::Int => quote! { i64 },
        StdTy::Float => quote! { f64 },
        StdTy::Bool => quote! { bool },
        StdTy::Null => quote! { () },
        StdTy::Never => quote! { ::core::convert::Infallible },
        StdTy::String => runtime_ty(root, "Str"),
        StdTy::Bytes => runtime_ty(root, "Bytes"),
        StdTy::Bigint => runtime_ty(root, "Bigint"),
        StdTy::Enum(path) => type_path(root, path),
        StdTy::Class { path, .. } => {
            let class = type_path(root, path);
            quote! { #class::Instance }
        }
        StdTy::List(element) => {
            let array = runtime_ty(root, "Array");
            let element = marker_ty(root, element);
            quote! { #array<#element> }
        }
        StdTy::Map(key, value) => {
            let map = runtime_ty(root, "Map");
            let key = marker_ty(root, key);
            let value = marker_ty(root, value);
            quote! { #map<#key, #value> }
        }
        StdTy::Tuple(elements) => tuple(elements.iter().map(|ty| marker_ty(root, ty))),
        StdTy::Option(ty) => {
            let ty = marker_ty(root, ty);
            quote! { ::core::option::Option<#ty> }
        }
        StdTy::Type => {
            let ty = runtime_ty(root, "Type");
            quote! { #ty<'static> }
        }
        StdTy::Func { params, ret } => {
            let func = runtime_ty(root, "Func");
            let params = tuple(params.iter().map(|ty| marker_ty(root, ty)));
            let ret = marker_ty(root, ret);
            quote! { #func<#params, #ret> }
        }
        StdTy::Any => runtime_ty(root, "Any"),
    }
}

/// The type of a value in a function that works with BAML objects.
pub(super) fn rooted_ty(root: &TokenStream, is_async: bool, ty: &StdTy) -> TokenStream {
    match ty {
        _ if ty.is_plain_value() => marker_ty(root, ty),
        StdTy::Type => {
            let ty = runtime_ty(root, if is_async { "AsyncType" } else { "Type" });
            quote! { #ty<'s> }
        }
        StdTy::Option(ty) => {
            let ty = rooted_ty(root, is_async, ty);
            quote! { ::core::option::Option<#ty> }
        }
        _ => {
            let handle = runtime_ty(root, if is_async { "AsyncRoot" } else { "Root" });
            let marker = marker_ty(root, ty);
            quote! { #handle<'s, #marker> }
        }
    }
}

/// The declaration of a function in its trait.
pub(super) fn signature(root: &TokenStream, function: &RustFn) -> TokenStream {
    let mode = function.mode;
    let is_async = mode.is_async();
    let name = rust_ident(&function.name);

    let mut params: Vec<TokenStream> = Vec::new();
    if function.takes_self {
        params.push(quote! { &self });
    }
    match mode {
        CallMode::GcSync => {
            let gc = runtime_ty(root, "Gc");
            params.push(quote! { gc: &mut #gc<'s> });
        }
        CallMode::GcAsync => {
            let cx = runtime_ty(root, "AsyncCx");
            params.push(quote! { cx: &mut #cx<'s> });
        }
        CallMode::BareScalar | CallMode::OwnedSync | CallMode::OwnedAsync => {}
    }
    for (index, param) in function.type_params.iter().enumerate() {
        let name = format_ident!("type_param_{}_{}", index, param.to_ascii_lowercase());
        let ty = rooted_ty(root, is_async, &StdTy::Type);
        params.push(quote! { #name: #ty });
    }
    for (name, ty) in &function.params {
        let name = rust_ident(name);
        let ty = if mode.is_gc() {
            rooted_ty(root, is_async, ty)
        } else {
            param_ty(root, mode, ty)
        };
        params.push(quote! { #name: #ty });
    }

    let value_ty = |ty| {
        if mode.is_gc() {
            rooted_ty(root, is_async, ty)
        } else {
            owned_ty(root, ty)
        }
    };
    let ok = if function.returns_self {
        quote! { Self }
    } else {
        value_ty(&function.return_ty)
    };
    let lifetime = mode.is_gc().then(|| quote! { <'s> });
    let error = match (&function.throws, mode) {
        (Throws::Never, CallMode::GcSync) => Some(quote! { #root::Panic<'s> }),
        (Throws::Never, CallMode::GcAsync) => Some(quote! { #root::AsyncPanic<'s> }),
        (Throws::Never, _) => None,
        (Throws::One(ty), _) => {
            let ty = value_ty(ty);
            Some(match mode {
                CallMode::GcSync => quote! { #root::GcThrow<'s, #ty> },
                CallMode::GcAsync => quote! { #root::AsyncGcThrow<'s, #ty> },
                _ => quote! { #root::OwnedThrow<#ty> },
            })
        }
        (Throws::Many { enum_name, .. }, _) => {
            let name = rust_ident(enum_name);
            Some(quote! { #name #lifetime })
        }
    };
    let mut output = match error {
        Some(error) => quote! { ::core::result::Result<#ok, #error> },
        None => ok,
    };
    if is_async {
        output = quote! {
            impl ::core::future::Future<Output = #output> + ::core::marker::Send
        };
    }
    quote! { fn #name #lifetime (#(#params),*) -> #output }
}

/// `count` names for local variables.
pub(super) fn locals(prefix: &str, count: usize) -> Vec<Ident> {
    (0..count)
        .map(|i| format_ident!("{}{}", prefix, i))
        .collect()
}

fn tuple(elements: impl ExactSizeIterator<Item = TokenStream>) -> TokenStream {
    if elements.len() == 1 {
        quote! { (#(#elements),*,) }
    } else {
        quote! { (#(#elements),*) }
    }
}

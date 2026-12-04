//! Shared Rust type rendering from [`PlannedTy`] for all emitters.

use proc_macro2::TokenStream;
use quote::quote;

use crate::{
    ident::rust_ident,
    plan::{CallMode, PlannedRustFn, PlannedTy, ThrowsPlan, TypePath},
};

/// Render a [`TypePath`] under `root` (e.g. `crate` or `baml_bindings`).
pub(crate) fn render_type_path(root: &TokenStream, path: &TypePath) -> TokenStream {
    let mods = path.modules.iter().map(|m| rust_ident(m));
    let name = rust_ident(&path.name);
    quote! { #root #(::#mods)* ::#name }
}

/// Render a [`PlannedTy`] in its **owned sync parameter** form (zero-copy `&str` / `&[u8]`).
pub(crate) fn render_owned_sync_param_ty(root: &TokenStream, ty: &PlannedTy) -> TokenStream {
    match ty {
        PlannedTy::String => quote! { &str },
        PlannedTy::Uint8Array => quote! { &[u8] },
        other => render_owned_ty(root, other),
    }
}

/// Render a [`PlannedTy`] in its **owned** form (return type & `//rust:async` param).
pub(crate) fn render_owned_ty(root: &TokenStream, ty: &PlannedTy) -> TokenStream {
    match ty {
        PlannedTy::Int => quote! { i64 },
        PlannedTy::Float => quote! { f64 },
        PlannedTy::Bool => quote! { bool },
        PlannedTy::Null => quote! { () },
        PlannedTy::Never => quote! { ::core::convert::Infallible },
        PlannedTy::String => quote! { ::std::string::String },
        PlannedTy::Uint8Array => quote! { ::std::vec::Vec<u8> },
        PlannedTy::Bigint => quote! { #root::__rt::BigInt },
        PlannedTy::Enum(path) => render_type_path(root, path),
        PlannedTy::Class { path, .. } => {
            let p = render_type_path(root, path);
            quote! { #p::Owned }
        }
        PlannedTy::List(inner) => {
            let inner_ty = render_owned_ty(root, inner);
            quote! { ::std::vec::Vec<#inner_ty> }
        }
        PlannedTy::Map { key, value } => {
            let k = render_owned_ty(root, key);
            let v = render_owned_ty(root, value);
            quote! { ::std::vec::Vec<(#k, #v)> }
        }
        PlannedTy::Tuple(elems) => render_tuple(elems.iter().map(|e| render_owned_ty(root, e))),
        PlannedTy::Option(inner) => {
            let inner_ty = render_owned_ty(root, inner);
            quote! { ::core::option::Option<#inner_ty> }
        }
        PlannedTy::TypeHandle | PlannedTy::Func { .. } | PlannedTy::Any => {
            unreachable!("non-owned type reached render_owned_ty: {ty:?}")
        }
    }
}

/// Render a [`PlannedTy`] as a **marker** type `M` (used inside `Root<'s, M>`, `Array<M>`, etc.).
pub(crate) fn render_marker_ty(root: &TokenStream, ty: &PlannedTy) -> TokenStream {
    match ty {
        PlannedTy::Int => quote! { i64 },
        PlannedTy::Float => quote! { f64 },
        PlannedTy::Bool => quote! { bool },
        PlannedTy::Null => quote! { () },
        PlannedTy::Never => quote! { ::core::convert::Infallible },
        PlannedTy::String => quote! { #root::__rt::Str },
        PlannedTy::Uint8Array => quote! { #root::__rt::Bytes },
        PlannedTy::Bigint => quote! { #root::__rt::Bigint },
        PlannedTy::Enum(path) => render_type_path(root, path),
        PlannedTy::Class { path, .. } => {
            let p = render_type_path(root, path);
            quote! { #p::Instance }
        }
        PlannedTy::List(inner) => {
            let m = render_marker_ty(root, inner);
            quote! { #root::__rt::Array<#m> }
        }
        PlannedTy::Map { key, value } => {
            let k = render_marker_ty(root, key);
            let v = render_marker_ty(root, value);
            quote! { #root::__rt::Map<#k, #v> }
        }
        PlannedTy::Tuple(elems) => render_tuple(elems.iter().map(|e| render_marker_ty(root, e))),
        PlannedTy::Option(inner) => {
            let m = render_marker_ty(root, inner);
            quote! { ::core::option::Option<#m> }
        }
        PlannedTy::TypeHandle => quote! { #root::__rt::Type<'static> },
        PlannedTy::Func { params, ret } => {
            let args = render_tuple(params.iter().map(|p| render_marker_ty(root, p)));
            let r = render_marker_ty(root, ret);
            quote! { #root::__rt::Func<#args, #r> }
        }
        PlannedTy::Any => quote! { #root::__rt::Any },
    }
}

/// Render a [`PlannedTy`] in its **rooted (`'s`)** form for `//rust:gc` parameters & returns.
pub(crate) fn render_rooted_ty(root: &TokenStream, ty: &PlannedTy) -> TokenStream {
    match ty {
        PlannedTy::Int => quote! { i64 },
        PlannedTy::Float => quote! { f64 },
        PlannedTy::Bool => quote! { bool },
        PlannedTy::Null => quote! { () },
        PlannedTy::Never => quote! { ::core::convert::Infallible },
        PlannedTy::Enum(path) => render_type_path(root, path),
        PlannedTy::TypeHandle => quote! { #root::__rt::Type<'s> },
        PlannedTy::Option(inner) => {
            let inner_rooted = render_rooted_ty(root, inner);
            quote! { ::core::option::Option<#inner_rooted> }
        }
        other => {
            let marker = render_marker_ty(root, other);
            quote! { #root::__rt::Root<'s, #marker> }
        }
    }
}

/// Render the full Rust method signature (params + return type) for a [`PlannedRustFn`].
///
/// `error_enum_prefix` is the module path where a generated `<FnName>Error` enum lives
/// (e.g. empty inside the trait's own module, or `baml_bindings::ns` inside a scaffold).
pub(crate) fn render_trait_method_signature(
    root: &TokenStream,
    error_enum_prefix: Option<&TokenStream>,
    func: &PlannedRustFn,
    for_scaffold_async_fn: bool,
) -> TokenStream {
    let fn_ident = rust_ident(&func.name);
    let is_gc = func.mode.is_gc();
    let is_async = func.mode.is_async();

    let generics = if is_gc {
        quote! { <'s> }
    } else {
        quote! {}
    };

    let mut params_ts: Vec<TokenStream> = Vec::new();
    if func.is_rust_class_self_method {
        params_ts.push(quote! { &self });
    }
    match func.mode {
        CallMode::GcSync => {
            params_ts.push(quote! { cx: &mut #root::__rt::Scope<'s> });
        }
        CallMode::GcAsync => {
            params_ts.push(quote! { cx: &mut #root::__rt::AsyncScope<'s> });
        }
        CallMode::OwnedSync { .. } | CallMode::OwnedAsync => {}
    }
    if is_gc {
        for (idx, tp) in func.type_param_names.iter().enumerate() {
            let tp_ident = rust_ident(&format!("type_param_{}_{}", idx, tp.to_ascii_lowercase()));
            params_ts.push(quote! { #tp_ident: #root::__rt::Type<'s> });
        }
    }
    for param in &func.params {
        let p_ident = rust_ident(&param.name);
        let p_ty = match func.mode {
            CallMode::OwnedSync { .. } => render_owned_sync_param_ty(root, &param.ty),
            CallMode::OwnedAsync => render_owned_ty(root, &param.ty),
            CallMode::GcSync | CallMode::GcAsync => render_rooted_ty(root, &param.ty),
        };
        params_ts.push(quote! { #p_ident: #p_ty });
    }

    let ok_ty = if func.returns_own_rust_class {
        quote! { Self }
    } else if is_gc {
        render_rooted_ty(root, &func.return_ty)
    } else {
        render_owned_ty(root, &func.return_ty)
    };

    let output_ty = match (is_gc, &func.throws) {
        (false, ThrowsPlan::Never) => ok_ty,
        (true, ThrowsPlan::Never) => {
            quote! { ::core::result::Result<#ok_ty, #root::Panic<'s>> }
        }
        (false, ThrowsPlan::Single(err_ty)) => {
            let e = render_owned_ty(root, err_ty);
            quote! { ::core::result::Result<#ok_ty, #root::OwnedThrow<#e>> }
        }
        (true, ThrowsPlan::Single(err_ty)) => {
            let e = render_rooted_ty(root, err_ty);
            quote! { ::core::result::Result<#ok_ty, #root::GcThrow<'s, #e>> }
        }
        (false, ThrowsPlan::Union { enum_name, .. }) => {
            let e_ident = rust_ident(enum_name);
            let e_path = match error_enum_prefix {
                Some(prefix) => quote! { #prefix::#e_ident },
                None => quote! { #e_ident },
            };
            quote! { ::core::result::Result<#ok_ty, #e_path> }
        }
        (true, ThrowsPlan::Union { enum_name, .. }) => {
            let e_ident = rust_ident(enum_name);
            let e_path = match error_enum_prefix {
                Some(prefix) => quote! { #prefix::#e_ident<'s> },
                None => quote! { #e_ident<'s> },
            };
            quote! { ::core::result::Result<#ok_ty, #e_path> }
        }
    };

    if is_async && for_scaffold_async_fn {
        quote! {
            async fn #fn_ident #generics (#(#params_ts),*) -> #output_ty
        }
    } else if is_async {
        quote! {
            fn #fn_ident #generics (#(#params_ts),*) -> impl ::core::future::Future<Output = #output_ty> + ::core::marker::Send
        }
    } else {
        quote! {
            fn #fn_ident #generics (#(#params_ts),*) -> #output_ty
        }
    }
}

fn render_tuple(mut iter: impl ExactSizeIterator<Item = TokenStream>) -> TokenStream {
    match iter.len() {
        0 => quote! { () },
        1 => {
            let only = iter.next().expect("len == 1");
            quote! { (#only,) }
        }
        _ => quote! { (#(#iter),*) },
    }
}

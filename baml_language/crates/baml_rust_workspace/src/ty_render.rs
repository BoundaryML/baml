//! Shared Rust type rendering from [`PlannedTy`] for all emitters.

use std::collections::BTreeMap;

use proc_macro2::TokenStream;
use quote::quote;

use crate::{
    ident::rust_ident,
    plan::{CallMode, PlannedRustFn, PlannedTy, ThrowsPlan, TypePath},
};

/// How owned-mode same-crate `rust class` types are rendered in Rust signatures.
#[derive(Clone, Copy)]
pub(crate) enum RustClassRender<'a> {
    /// Same-crate `rust class`es are not allowed in this context (e.g. `common_bindings`).
    Forbidden,
    /// Single-crate mode / scaffolds: render directly under `user_root` (e.g. `crate::fs::File`).
    DirectCrate(&'a TokenStream),
    /// Multi-crate `bindings_<crate>` trait definition: render own enclosing class as `Self`,
    /// and any other same-crate `rust class` as `Self::<Assoc>`.
    TraitAssoc {
        enclosing: Option<&'a TypePath>,
        assoc_names: &'a BTreeMap<TypePath, String>,
    },
}

/// Render a [`TypePath`] under `root` (e.g. `crate` or `baml_bindings`).
pub(crate) fn render_type_path(root: &TokenStream, path: &TypePath) -> TokenStream {
    let mods = path.modules.iter().map(|m| rust_ident(m));
    let name = rust_ident(&path.name);
    quote! { #root #(::#mods)* ::#name }
}

fn render_rust_class_ty(rc_render: RustClassRender<'_>, path: &TypePath) -> TokenStream {
    match rc_render {
        RustClassRender::Forbidden => {
            unreachable!("rust class reached forbidden owned render context: {path:?}")
        }
        RustClassRender::DirectCrate(user_root) => render_type_path(user_root, path),
        RustClassRender::TraitAssoc {
            enclosing,
            assoc_names,
        } => {
            if enclosing == Some(path) {
                quote! { Self }
            } else {
                let assoc = assoc_names
                    .get(path)
                    .unwrap_or_else(|| panic!("missing associated type for rust class {path:?}"));
                let assoc_ident = rust_ident(assoc);
                quote! { Self::#assoc_ident }
            }
        }
    }
}

/// Render a [`PlannedTy`] in its **owned parameter** form (`is_sync_top_level` enables
/// zero-copy `&str`, `&[u8]`, and `&RustClass` borrows; nested/async `rust class`es use `Arc<T>`).
pub(crate) fn render_owned_param_ty(
    root: &TokenStream,
    rc_render: RustClassRender<'_>,
    is_sync_top_level: bool,
    ty: &PlannedTy,
) -> TokenStream {
    match ty {
        PlannedTy::String if is_sync_top_level => quote! { &str },
        PlannedTy::Uint8Array if is_sync_top_level => quote! { &[u8] },
        PlannedTy::Class {
            path,
            is_rust_class: true,
            ..
        } => {
            let cls_ty = render_rust_class_ty(rc_render, path);
            if is_sync_top_level {
                quote! { &#cls_ty }
            } else {
                quote! { ::std::sync::Arc<#cls_ty> }
            }
        }
        PlannedTy::List(inner) => {
            let inner_ty = render_owned_param_ty(root, rc_render, false, inner);
            quote! { ::std::vec::Vec<#inner_ty> }
        }
        PlannedTy::Map { key, value } => {
            let k = render_owned_param_ty(root, rc_render, false, key);
            let v = render_owned_param_ty(root, rc_render, false, value);
            quote! { ::std::vec::Vec<(#k, #v)> }
        }
        PlannedTy::Tuple(elems) => render_tuple(
            elems
                .iter()
                .map(|e| render_owned_param_ty(root, rc_render, false, e)),
        ),
        PlannedTy::Option(inner) => {
            let inner_ty = render_owned_param_ty(root, rc_render, false, inner);
            quote! { ::core::option::Option<#inner_ty> }
        }
        other => render_owned_ty(root, rc_render, other),
    }
}

/// Render a [`PlannedTy`] in its **owned** form (return type & `Owned` struct fields).
pub(crate) fn render_owned_ty(
    root: &TokenStream,
    rc_render: RustClassRender<'_>,
    ty: &PlannedTy,
) -> TokenStream {
    match ty {
        PlannedTy::Int => quote! { i64 },
        PlannedTy::Float => quote! { f64 },
        PlannedTy::Bool => quote! { bool },
        PlannedTy::Null => quote! { () },
        PlannedTy::Never => quote! { ::core::convert::Infallible },
        PlannedTy::String => quote! { ::std::string::String },
        PlannedTy::Uint8Array => quote! { ::std::vec::Vec<u8> },
        PlannedTy::Bigint => quote! { #root::__rt::BigInt },
        PlannedTy::Enum { path, .. }
        | PlannedTy::LiteralEnum(path)
        | PlannedTy::LiteralUnit(path) => render_type_path(root, path),
        PlannedTy::Class {
            path,
            is_rust_class: true,
            ..
        } => render_rust_class_ty(rc_render, path),
        PlannedTy::Class { path, .. } => {
            let p = render_type_path(root, path);
            quote! { #p::Owned }
        }
        PlannedTy::List(inner) => {
            let inner_ty = render_owned_ty(root, rc_render, inner);
            quote! { ::std::vec::Vec<#inner_ty> }
        }
        PlannedTy::Map { key, value } => {
            let k = render_owned_ty(root, rc_render, key);
            let v = render_owned_ty(root, rc_render, value);
            quote! { ::std::vec::Vec<(#k, #v)> }
        }
        PlannedTy::Tuple(elems) => {
            render_tuple(elems.iter().map(|e| render_owned_ty(root, rc_render, e)))
        }
        PlannedTy::Option(inner) => {
            let inner_ty = render_owned_ty(root, rc_render, inner);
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
        PlannedTy::Enum { path, .. }
        | PlannedTy::LiteralEnum(path)
        | PlannedTy::LiteralUnit(path) => render_type_path(root, path),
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

/// Render a [`PlannedTy`] in its **sync rooted (`'s`)** form for sync `//rust:gc` parameters & returns.
pub(crate) fn render_rooted_ty(root: &TokenStream, ty: &PlannedTy) -> TokenStream {
    match ty {
        PlannedTy::Int => quote! { i64 },
        PlannedTy::Float => quote! { f64 },
        PlannedTy::Bool => quote! { bool },
        PlannedTy::Null => quote! { () },
        PlannedTy::Never => quote! { ::core::convert::Infallible },
        PlannedTy::Enum { path, .. }
        | PlannedTy::LiteralEnum(path)
        | PlannedTy::LiteralUnit(path) => render_type_path(root, path),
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

/// Render a [`PlannedTy`] in its **async rooted (`'s`)** form (`AsyncRoot`/`AsyncType`)
/// for `//rust:gc` + `//rust:async` parameters & returns (`NB-85`).
pub(crate) fn render_async_rooted_ty(root: &TokenStream, ty: &PlannedTy) -> TokenStream {
    match ty {
        PlannedTy::Int => quote! { i64 },
        PlannedTy::Float => quote! { f64 },
        PlannedTy::Bool => quote! { bool },
        PlannedTy::Null => quote! { () },
        PlannedTy::Never => quote! { ::core::convert::Infallible },
        PlannedTy::Enum { path, .. }
        | PlannedTy::LiteralEnum(path)
        | PlannedTy::LiteralUnit(path) => render_type_path(root, path),
        PlannedTy::TypeHandle => quote! { #root::__rt::AsyncType<'s> },
        PlannedTy::Option(inner) => {
            let inner_rooted = render_async_rooted_ty(root, inner);
            quote! { ::core::option::Option<#inner_rooted> }
        }
        other => {
            let marker = render_marker_ty(root, other);
            quote! { #root::__rt::AsyncRoot<'s, #marker> }
        }
    }
}

/// Render the full Rust method signature (params + return type) for a [`PlannedRustFn`].
///
/// `error_enum_prefix` is the module path where a generated `<FnName>Error` enum lives
/// (e.g. empty inside the trait's own module, or `baml_bindings::ns` inside a scaffold).
pub(crate) fn render_trait_method_signature(
    root: &TokenStream,
    rc_render: RustClassRender<'_>,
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
            params_ts.push(quote! { gc: &mut #root::__rt::Gc<'s> });
        }
        CallMode::GcAsync => {
            params_ts.push(quote! { cx: &mut #root::__rt::AsyncCx<'s> });
        }
        CallMode::OwnedSync { .. } | CallMode::OwnedAsync => {}
    }
    if is_gc {
        for (idx, tp) in func.type_param_names.iter().enumerate() {
            let tp_ident = rust_ident(&format!("type_param_{}_{}", idx, tp.to_ascii_lowercase()));
            if is_async {
                params_ts.push(quote! { #tp_ident: #root::__rt::AsyncType<'s> });
            } else {
                params_ts.push(quote! { #tp_ident: #root::__rt::Type<'s> });
            }
        }
    }
    for param in &func.params {
        let p_ident = rust_ident(&param.name);
        let p_ty = match func.mode {
            CallMode::OwnedSync { .. } => render_owned_param_ty(root, rc_render, true, &param.ty),
            CallMode::OwnedAsync => render_owned_param_ty(root, rc_render, false, &param.ty),
            CallMode::GcSync => render_rooted_ty(root, &param.ty),
            CallMode::GcAsync => render_async_rooted_ty(root, &param.ty),
        };
        params_ts.push(quote! { #p_ident: #p_ty });
    }

    let ok_ty = if func.returns_own_rust_class {
        quote! { Self }
    } else if func.mode == CallMode::GcAsync {
        render_async_rooted_ty(root, &func.return_ty)
    } else if func.mode == CallMode::GcSync {
        render_rooted_ty(root, &func.return_ty)
    } else {
        render_owned_ty(root, rc_render, &func.return_ty)
    };

    let output_ty = match (func.mode, &func.throws) {
        (CallMode::OwnedSync { .. } | CallMode::OwnedAsync, ThrowsPlan::Never) => ok_ty,
        (CallMode::GcSync, ThrowsPlan::Never) => {
            quote! { ::core::result::Result<#ok_ty, #root::Panic<'s>> }
        }
        (CallMode::GcAsync, ThrowsPlan::Never) => {
            quote! { ::core::result::Result<#ok_ty, #root::AsyncPanic<'s>> }
        }
        (CallMode::OwnedSync { .. } | CallMode::OwnedAsync, ThrowsPlan::Single(err_ty)) => {
            let e = render_owned_ty(root, RustClassRender::Forbidden, err_ty);
            quote! { ::core::result::Result<#ok_ty, #root::OwnedThrow<#e>> }
        }
        (CallMode::GcSync, ThrowsPlan::Single(err_ty)) => {
            let e = render_rooted_ty(root, err_ty);
            quote! { ::core::result::Result<#ok_ty, #root::GcThrow<'s, #e>> }
        }
        (CallMode::GcAsync, ThrowsPlan::Single(err_ty)) => {
            let e = render_async_rooted_ty(root, err_ty);
            quote! { ::core::result::Result<#ok_ty, #root::AsyncGcThrow<'s, #e>> }
        }
        (
            CallMode::OwnedSync { .. } | CallMode::OwnedAsync,
            ThrowsPlan::Union { enum_name, .. },
        ) => {
            let e_ident = rust_ident(enum_name);
            let e_path = match error_enum_prefix {
                Some(prefix) => quote! { #prefix::#e_ident },
                None => quote! { #e_ident },
            };
            quote! { ::core::result::Result<#ok_ty, #e_path> }
        }
        (CallMode::GcSync | CallMode::GcAsync, ThrowsPlan::Union { enum_name, .. }) => {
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

/// Whether `ty` contains a `Map` (which shares Rust type `Vec<(K, V)>` with
/// `List<(K, V)>`), a tuple of arity `> 2`, or a same-crate `rust class`,
/// requiring explicit structural marshaling instead of bare `FromRawVal`/`ToRawVal`
/// trait dispatch.
pub(crate) fn needs_custom_marshal(ty: &PlannedTy) -> bool {
    match ty {
        PlannedTy::Map { .. }
        | PlannedTy::Class {
            is_rust_class: true,
            ..
        } => true,
        PlannedTy::List(inner) | PlannedTy::Option(inner) => needs_custom_marshal(inner),
        PlannedTy::Tuple(elems) => elems.len() > 2 || elems.iter().any(needs_custom_marshal),
        _ => false,
    }
}

/// Render an expression decoding `raw_expr: RawVal` into an owned Rust value of `ty`.
pub(crate) fn render_from_raw_expr(
    ty: &PlannedTy,
    user_root: Option<&TokenStream>,
    ctx_expr: &TokenStream,
    raw_expr: &TokenStream,
) -> TokenStream {
    if !needs_custom_marshal(ty) {
        return quote! { unsafe { ::baml_native_rt::__glue::__FromRawVal::from_raw(#ctx_expr, #raw_expr) } };
    }
    let c = quote! { __ctx };
    let r = quote! { __raw };
    match ty {
        PlannedTy::Class {
            path,
            is_rust_class: true,
            ..
        } => {
            let root = user_root.expect("user_root required to decode same-crate rust class");
            let cls_path = render_type_path(root, path);
            quote! {
                unsafe { ::baml_native_rt::__glue::share_rust_class::<#cls_path>(#raw_expr) }
            }
        }
        PlannedTy::Map { key, value } => {
            let k = render_from_raw_expr(key, user_root, &c, &r);
            let v = render_from_raw_expr(value, user_root, &c, &r);
            quote! {
                unsafe {
                    ::baml_native_rt::__glue::take_map_with(
                        #ctx_expr,
                        #raw_expr,
                        |__ctx, __raw| #k,
                        |__ctx, __raw| #v,
                    )
                }
            }
        }
        PlannedTy::List(inner) => {
            let inner_expr = render_from_raw_expr(inner, user_root, &c, &r);
            quote! {
                unsafe {
                    ::baml_native_rt::__glue::take_list_with(
                        #ctx_expr,
                        #raw_expr,
                        |__ctx, __raw| #inner_expr,
                    )
                }
            }
        }
        PlannedTy::Option(inner) => {
            let inner_expr = render_from_raw_expr(inner, user_root, ctx_expr, &r);
            quote! {
                {
                    let __raw = #raw_expr;
                    if __raw.is_null() {
                        ::core::option::Option::None
                    } else {
                        ::core::option::Option::Some(#inner_expr)
                    }
                }
            }
        }
        PlannedTy::Tuple(elems) => {
            if elems.is_empty() {
                quote! { () }
            } else if elems.len() == 1 {
                let e0 = render_from_raw_expr(&elems[0], user_root, ctx_expr, &r);
                quote! {
                    {
                        let __tup = #raw_expr;
                        let __raw = unsafe { ::baml_native_rt::__glue::tuple_get(__tup, 0usize) };
                        (#e0,)
                    }
                }
            } else {
                let items = elems.iter().enumerate().map(|(i, e)| {
                    let e_expr = render_from_raw_expr(e, user_root, ctx_expr, &r);
                    quote! {
                        {
                            let __raw = unsafe { ::baml_native_rt::__glue::tuple_get(__tup, #i) };
                            #e_expr
                        }
                    }
                });
                quote! {
                    {
                        let __tup = #raw_expr;
                        (#(#items),*)
                    }
                }
            }
        }
        _ => {
            quote! { unsafe { ::baml_native_rt::__glue::__FromRawVal::from_raw(#ctx_expr, #raw_expr) } }
        }
    }
}

/// Render an expression producing a runtime `TypeObject` `RawVal` for `ty`.
pub(crate) fn render_baml_type_expr(ty: &PlannedTy, ctx_expr: &TokenStream) -> TokenStream {
    match ty {
        PlannedTy::Int => {
            quote! { unsafe { ::baml_native_rt::__glue::type_prim(#ctx_expr, ::baml_native_rt::__glue::PRIM_INT) } }
        }
        PlannedTy::Float => {
            quote! { unsafe { ::baml_native_rt::__glue::type_prim(#ctx_expr, ::baml_native_rt::__glue::PRIM_FLOAT) } }
        }
        PlannedTy::Bool => {
            quote! { unsafe { ::baml_native_rt::__glue::type_prim(#ctx_expr, ::baml_native_rt::__glue::PRIM_BOOL) } }
        }
        PlannedTy::Null => {
            quote! { unsafe { ::baml_native_rt::__glue::type_prim(#ctx_expr, ::baml_native_rt::__glue::PRIM_NULL) } }
        }
        PlannedTy::Never => {
            quote! { unsafe { ::baml_native_rt::__glue::type_prim(#ctx_expr, ::baml_native_rt::__glue::PRIM_NEVER) } }
        }
        PlannedTy::String => {
            quote! { unsafe { ::baml_native_rt::__glue::type_prim(#ctx_expr, ::baml_native_rt::__glue::PRIM_STRING) } }
        }
        PlannedTy::Uint8Array => {
            quote! { unsafe { ::baml_native_rt::__glue::type_prim(#ctx_expr, ::baml_native_rt::__glue::PRIM_BYTES) } }
        }
        PlannedTy::Bigint => {
            quote! { unsafe { ::baml_native_rt::__glue::type_prim(#ctx_expr, ::baml_native_rt::__glue::PRIM_BIGINT) } }
        }
        PlannedTy::TypeHandle => {
            quote! { unsafe { ::baml_native_rt::__glue::type_prim(#ctx_expr, ::baml_native_rt::__glue::PRIM_TYPE) } }
        }
        PlannedTy::Class { symbol_name, .. } if !symbol_name.is_empty() => {
            let cls_sym = rust_ident(symbol_name);
            quote! {
                {
                    unsafe extern "C" {
                        static #cls_sym: *const u8;
                    }
                    unsafe { ::baml_native_rt::__glue::type_class(#ctx_expr, #cls_sym) }
                }
            }
        }
        PlannedTy::Enum { symbol_name, .. } if !symbol_name.is_empty() => {
            let enum_sym = rust_ident(symbol_name);
            quote! {
                {
                    unsafe extern "C" {
                        static #enum_sym: *const u8;
                    }
                    unsafe { ::baml_native_rt::__glue::type_enum(#ctx_expr, #enum_sym) }
                }
            }
        }
        PlannedTy::List(inner) => {
            let inner_ty = render_baml_type_expr(inner, &quote! { __ctx });
            quote! {
                {
                    let __ctx = #ctx_expr;
                    let __inner_ty = #inner_ty;
                    unsafe { ::baml_native_rt::__glue::type_list(__ctx, __inner_ty) }
                }
            }
        }
        PlannedTy::Map { key, value } => {
            let k_ty = render_baml_type_expr(key, &quote! { __ctx });
            let v_ty = render_baml_type_expr(value, &quote! { __ctx });
            quote! {
                {
                    let __ctx = #ctx_expr;
                    let _root_guard = unsafe { ::baml_native_rt::__glue::RootMarkGuard::enter(__ctx) };
                    let __kt = #k_ty;
                    let __sk = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __kt) };
                    let __vt = #v_ty;
                    let __sv = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __vt) };
                    let __kt_live = unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, __sk) };
                    let __vt_live = unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, __sv) };
                    unsafe { ::baml_native_rt::__glue::type_map(__ctx, __kt_live, __vt_live) }
                }
            }
        }
        PlannedTy::Option(inner) => {
            let inner_ty = render_baml_type_expr(inner, &quote! { __ctx });
            quote! {
                {
                    let __ctx = #ctx_expr;
                    let __inner_ty = #inner_ty;
                    unsafe { ::baml_native_rt::__glue::type_optional(__ctx, __inner_ty) }
                }
            }
        }
        PlannedTy::Tuple(elems) => {
            let slot_idents: Vec<proc_macro2::Ident> = (0..elems.len())
                .map(|i| rust_ident(&format!("__ts{i}")))
                .collect();
            let push_stmts = elems.iter().enumerate().map(|(i, e)| {
                let si = &slot_idents[i];
                let et = render_baml_type_expr(e, &quote! { __ctx });
                quote! {
                    let __tv = #et;
                    let #si = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __tv) };
                }
            });
            let read_exprs = slot_idents.iter().map(|si| {
                quote! { unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, #si) } }
            });
            quote! {
                {
                    let __ctx = #ctx_expr;
                    let _root_guard = unsafe { ::baml_native_rt::__glue::RootMarkGuard::enter(__ctx) };
                    #(#push_stmts)*
                    let __elem_tys = [#(#read_exprs),*];
                    unsafe { ::baml_native_rt::__glue::type_tuple(__ctx, &__elem_tys) }
                }
            }
        }
        _ => {
            quote! { unsafe { ::baml_native_rt::__glue::type_prim(#ctx_expr, ::baml_native_rt::__glue::PRIM_UNKNOWN) } }
        }
    }
}

/// Render an expression encoding `val_expr` of owned Rust type `ty` into a `RawVal`.
pub(crate) fn render_to_raw_expr(
    ty: &PlannedTy,
    user_root: Option<&TokenStream>,
    ctx_expr: &TokenStream,
    val_expr: &TokenStream,
) -> TokenStream {
    if !needs_custom_marshal(ty) {
        return quote! { unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(#val_expr, #ctx_expr) } };
    }
    let c = quote! { __ctx };
    let v = quote! { __val };
    match ty {
        PlannedTy::Class {
            path,
            is_rust_class: true,
            symbol_name,
            ..
        } => {
            let root = user_root.expect("user_root required to encode same-crate rust class");
            let cls_path = render_type_path(root, path);
            let cls_sym = rust_ident(symbol_name);
            quote! {
                {
                    unsafe extern "C" {
                        static #cls_sym: *const u8;
                    }
                    let __rc_val: #cls_path = #val_expr;
                    unsafe {
                        ::baml_native_rt::__glue::box_rust_class_by_class(
                            #ctx_expr,
                            #cls_sym,
                            __rc_val,
                        )
                    }
                }
            }
        }
        PlannedTy::Map { key, value } => {
            let k = render_to_raw_expr(key, user_root, &c, &v);
            let val = render_to_raw_expr(value, user_root, &c, &v);
            let k_ty = render_baml_type_expr(key, &c);
            let v_ty = render_baml_type_expr(value, &c);
            quote! {
                {
                    let __ctx = #ctx_expr;
                    let __entries = #val_expr;
                    let _root_guard = unsafe { ::baml_native_rt::__glue::RootMarkGuard::enter(__ctx) };
                    let __kt = #k_ty;
                    let __sk = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __kt) };
                    let __vt = #v_ty;
                    let __sv = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __vt) };
                    let __kt_live = unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, __sk) };
                    let __vt_live = unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, __sv) };
                    unsafe {
                        ::baml_native_rt::__glue::alloc_map_typed_with(
                            __ctx,
                            __kt_live,
                            __vt_live,
                            __entries,
                            |__ctx, __val| #k,
                            |__ctx, __val| #val,
                        )
                    }
                }
            }
        }
        PlannedTy::List(inner) => {
            let inner_expr = render_to_raw_expr(inner, user_root, &c, &v);
            let inner_ty = render_baml_type_expr(inner, &c);
            quote! {
                {
                    let __ctx = #ctx_expr;
                    let __items = #val_expr;
                    let __elem_ty = #inner_ty;
                    unsafe {
                        ::baml_native_rt::__glue::alloc_list_typed_with(
                            __ctx,
                            __elem_ty,
                            __items,
                            |__ctx, __val| #inner_expr,
                        )
                    }
                }
            }
        }
        PlannedTy::Option(inner) => {
            let inner_expr = render_to_raw_expr(inner, user_root, ctx_expr, &v);
            quote! {
                match #val_expr {
                    ::core::option::Option::Some(__val) => #inner_expr,
                    ::core::option::Option::None => ::baml_native_rt::__glue::RawVal::NULL,
                }
            }
        }
        PlannedTy::Tuple(elems) => {
            if elems.is_empty() {
                quote! { ::baml_native_rt::__glue::RawVal::NULL }
            } else {
                let elem_idents: Vec<proc_macro2::Ident> = (0..elems.len())
                    .map(|i| rust_ident(&format!("__t{i}")))
                    .collect();
                let slot_idents: Vec<proc_macro2::Ident> = (0..elems.len())
                    .map(|i| rust_ident(&format!("__s{i}")))
                    .collect();
                let ty_slot_idents: Vec<proc_macro2::Ident> = (0..elems.len())
                    .map(|i| rust_ident(&format!("__ts{i}")))
                    .collect();
                let pattern = if elems.len() == 1 {
                    let e0 = &elem_idents[0];
                    quote! { (#e0,) }
                } else {
                    quote! { (#(#elem_idents),*) }
                };
                let push_ty_stmts = elems.iter().enumerate().map(|(i, e)| {
                    let tsi = &ty_slot_idents[i];
                    let ty_expr = render_baml_type_expr(e, &quote! { __ctx });
                    quote! {
                        let __tv = #ty_expr;
                        let #tsi = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __tv) };
                    }
                });
                let push_stmts = elems.iter().enumerate().map(|(i, e)| {
                    let ei = &elem_idents[i];
                    let si = &slot_idents[i];
                    let conv = render_to_raw_expr(e, user_root, &quote! { __ctx }, &quote! { #ei });
                    quote! {
                        let __v = #conv;
                        let #si = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __v) };
                    }
                });
                let read_ty_exprs = ty_slot_idents.iter().map(|tsi| {
                    quote! { unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, #tsi) } }
                });
                let read_exprs = slot_idents.iter().map(|si| {
                    quote! { unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, #si) } }
                });
                quote! {
                    {
                        let __ctx = #ctx_expr;
                        let #pattern = #val_expr;
                        let _root_guard = unsafe { ::baml_native_rt::__glue::RootMarkGuard::enter(__ctx) };
                        #(#push_ty_stmts)*
                        #(#push_stmts)*
                        let __elem_tys = [#(#read_ty_exprs),*];
                        let __elems = [#(#read_exprs),*];
                        unsafe { ::baml_native_rt::__glue::alloc_tuple_typed(__ctx, &__elem_tys, &__elems) }
                    }
                }
            }
        }
        _ => {
            quote! { unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(#val_expr, #ctx_expr) } }
        }
    }
}

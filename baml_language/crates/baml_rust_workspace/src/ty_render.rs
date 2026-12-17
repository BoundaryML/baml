//! Shared Rust type rendering from [`PlannedTy`] for all emitters.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::TokenStream;
use quote::quote;

use crate::{
    ident::rust_ident,
    plan::{CallMode, PlannedRustFn, PlannedTy, ThrowsPlan, TypePath},
};

/// How owned-mode same-crate `rust class` types are rendered in Rust signatures.
#[derive(Clone, Copy)]
pub(crate) enum RustClassRender<'a> {
    /// Same-crate `rust class`es are not allowed in this context (e.g. non-generic `common_bindings`).
    Forbidden,
    /// Single-crate mode / scaffolds: render directly under `user_root` (e.g. `crate::fs::File`).
    DirectCrate(&'a TokenStream),
    /// Multi-crate `bindings_<crate>` trait definition: render own enclosing class as `Self`,
    /// and any other same-crate `rust class` as `Self::<Assoc>`.
    TraitAssoc {
        enclosing: Option<&'a TypePath>,
        assoc_names: &'a BTreeMap<TypePath, String>,
    },
    /// Generic `C::Owned<__R0, ...>` struct definition inside `common_bindings`.
    GenericParams(&'a BTreeMap<TypePath, proc_macro2::Ident>),
}

/// Position of an owned parameter for zero-copy borrowing / leasing rules.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParamMode {
    /// Top-level `OwnedSync` parameter: `&str`, `&[u8]`, `&RustClass`.
    SyncTopLevel,
    /// Top-level `OwnedAsync` parameter: `StrLease`, `BytesLease`, `Arc<RustClass>`.
    AsyncTopLevel,
    /// Nested inside `Vec`, `Option`, tuple, map, or struct: `String`, `Vec<u8>`, `Arc<RustClass>`.
    Nested,
}

/// Rendering mode distinguishing user packages (`!is_stdlib`, full ergonomic API)
/// from first-party stdlib packages (`is_stdlib`, preserving checked-in `std_*` shapes).
#[derive(Clone, Copy)]
pub(crate) struct RenderStyle<'a> {
    pub(crate) is_stdlib: bool,
    pub(crate) shadowed: &'a BTreeSet<String>,
}

/// Render a runtime type name under `root`, falling back to `#root::__rt::#name`
/// for stdlib crates or when a root-level user type shadows `name`.
pub(crate) fn rt_ty(root: &TokenStream, style: RenderStyle<'_>, name: &str) -> TokenStream {
    let ident = rust_ident(name);
    if style.is_stdlib || style.shadowed.contains(name) {
        quote! { #root::__rt::#ident }
    } else {
        quote! { #root::#ident }
    }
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
        RustClassRender::GenericParams(map) => {
            let ident = map
                .get(path)
                .unwrap_or_else(|| panic!("missing generic param for rust class {path:?}"));
            quote! { #ident }
        }
    }
}

/// Render a [`PlannedTy`] in its **owned parameter** form.
pub(crate) fn render_owned_param_ty(
    root: &TokenStream,
    style: RenderStyle<'_>,
    rc_render: RustClassRender<'_>,
    mode: ParamMode,
    ty: &PlannedTy,
) -> TokenStream {
    match ty {
        PlannedTy::String if mode == ParamMode::SyncTopLevel => quote! { &str },
        PlannedTy::String if mode == ParamMode::AsyncTopLevel => rt_ty(
            root,
            style,
            if style.is_stdlib {
                "SmallStr"
            } else {
                "StrLease"
            },
        ),
        PlannedTy::Uint8Array if mode == ParamMode::SyncTopLevel => quote! { &[u8] },
        PlannedTy::Uint8Array if mode == ParamMode::AsyncTopLevel => {
            rt_ty(root, style, "BytesLease")
        }
        PlannedTy::Class {
            path,
            is_rust_class: true,
            ..
        } => {
            let cls_ty = render_rust_class_ty(rc_render, path);
            if mode == ParamMode::SyncTopLevel {
                quote! { &#cls_ty }
            } else {
                quote! { ::std::sync::Arc<#cls_ty> }
            }
        }
        PlannedTy::List(inner) => {
            let inner_ty = render_owned_param_ty(root, style, rc_render, ParamMode::Nested, inner);
            quote! { ::std::vec::Vec<#inner_ty> }
        }
        PlannedTy::Map { key, value } => {
            let k = render_owned_param_ty(root, style, rc_render, ParamMode::Nested, key);
            let v = render_owned_param_ty(root, style, rc_render, ParamMode::Nested, value);
            quote! { ::std::vec::Vec<(#k, #v)> }
        }
        PlannedTy::Tuple(elems) => render_tuple(
            elems
                .iter()
                .map(|e| render_owned_param_ty(root, style, rc_render, ParamMode::Nested, e)),
        ),
        PlannedTy::Option(inner) => {
            let inner_ty = render_owned_param_ty(root, style, rc_render, ParamMode::Nested, inner);
            quote! { ::core::option::Option<#inner_ty> }
        }
        other => render_owned_ty_inner(root, style, rc_render, mode == ParamMode::Nested, other),
    }
}

/// Render a [`PlannedTy`] in its **owned** form (return type & `Owned` struct fields).
pub(crate) fn render_owned_ty(
    root: &TokenStream,
    style: RenderStyle<'_>,
    rc_render: RustClassRender<'_>,
    ty: &PlannedTy,
) -> TokenStream {
    render_owned_ty_inner(root, style, rc_render, false, ty)
}

/// The path of the owned form of `ty`, a class or union named `path`.
fn render_owned_path(root: &TokenStream, ty: &PlannedTy, path: &TypePath) -> TokenStream {
    let p = render_type_path(root, path);
    match ty {
        PlannedTy::ConcreteUnion { .. } => p,
        _ => quote! { #p::Owned },
    }
}

fn render_owned_ty_inner(
    root: &TokenStream,
    style: RenderStyle<'_>,
    rc_render: RustClassRender<'_>,
    in_container: bool,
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
        PlannedTy::Bigint => rt_ty(root, style, "BigInt"),
        PlannedTy::Json => rt_ty(root, style, "Json"),
        PlannedTy::Enum { path, .. }
        | PlannedTy::LiteralEnum(path)
        | PlannedTy::LiteralUnit(path) => render_type_path(root, path),
        PlannedTy::Class {
            path,
            is_rust_class: true,
            ..
        } => {
            let cls_ty = render_rust_class_ty(rc_render, path);
            if matches!(rc_render, RustClassRender::GenericParams(_)) {
                cls_ty
            } else if in_container && !style.is_stdlib {
                quote! { ::std::sync::Arc<#cls_ty> }
            } else {
                cls_ty
            }
        }
        PlannedTy::Class { path, .. } | PlannedTy::ConcreteUnion { path, .. } => {
            let p = render_owned_path(root, ty, path);
            match ty.rust_class_params() {
                None => p,
                Some((params, _)) => {
                    let args = params.iter().map(|rc_path| {
                        let cls_ty = render_rust_class_ty(rc_render, rc_path);
                        if matches!(rc_render, RustClassRender::GenericParams(_)) {
                            cls_ty
                        } else {
                            quote! { ::std::sync::Arc<#cls_ty> }
                        }
                    });
                    quote! { #p<#(#args),*> }
                }
            }
        }
        PlannedTy::List(inner) => {
            let inner_ty = render_owned_ty_inner(root, style, rc_render, true, inner);
            quote! { ::std::vec::Vec<#inner_ty> }
        }
        PlannedTy::Map { key, value } => {
            let k = render_owned_ty_inner(root, style, rc_render, true, key);
            let v = render_owned_ty_inner(root, style, rc_render, true, value);
            quote! { ::std::vec::Vec<(#k, #v)> }
        }
        PlannedTy::Tuple(elems) => render_tuple(
            elems
                .iter()
                .map(|e| render_owned_ty_inner(root, style, rc_render, true, e)),
        ),
        PlannedTy::Option(inner) => {
            let inner_ty = render_owned_ty_inner(root, style, rc_render, true, inner);
            quote! { ::core::option::Option<#inner_ty> }
        }
        PlannedTy::TypeHandle | PlannedTy::Func { .. } | PlannedTy::Any => {
            unreachable!("non-owned type reached render_owned_ty: {ty:?}")
        }
    }
}

/// Render a [`PlannedTy`] as a **marker** type `M` (used inside `Root<'s, M>`, `Array<M>`, etc.).
pub(crate) fn render_marker_ty(
    root: &TokenStream,
    style: RenderStyle<'_>,
    ty: &PlannedTy,
) -> TokenStream {
    match ty {
        PlannedTy::Int => quote! { i64 },
        PlannedTy::Float => quote! { f64 },
        PlannedTy::Bool => quote! { bool },
        PlannedTy::Null => quote! { () },
        PlannedTy::Never => quote! { ::core::convert::Infallible },
        PlannedTy::String => rt_ty(root, style, "Str"),
        PlannedTy::Uint8Array => rt_ty(root, style, "Bytes"),
        PlannedTy::Bigint => rt_ty(root, style, "Bigint"),
        PlannedTy::Enum { path, .. }
        | PlannedTy::LiteralEnum(path)
        | PlannedTy::LiteralUnit(path) => render_type_path(root, path),
        PlannedTy::Class { path, .. } => {
            let p = render_type_path(root, path);
            quote! { #p::Instance }
        }
        PlannedTy::List(inner) => {
            let arr = rt_ty(root, style, "Array");
            let m = render_marker_ty(root, style, inner);
            quote! { #arr<#m> }
        }
        PlannedTy::Map { key, value } => {
            let map = rt_ty(root, style, "Map");
            let k = render_marker_ty(root, style, key);
            let v = render_marker_ty(root, style, value);
            quote! { #map<#k, #v> }
        }
        PlannedTy::Tuple(elems) => {
            render_tuple(elems.iter().map(|e| render_marker_ty(root, style, e)))
        }
        PlannedTy::Option(inner) => {
            let m = render_marker_ty(root, style, inner);
            quote! { ::core::option::Option<#m> }
        }
        PlannedTy::TypeHandle => {
            let ty_t = rt_ty(root, style, "Type");
            quote! { #ty_t<'static> }
        }
        PlannedTy::Func { params, ret } => {
            let func_t = rt_ty(root, style, "Func");
            let args = render_tuple(params.iter().map(|p| render_marker_ty(root, style, p)));
            let r = render_marker_ty(root, style, ret);
            quote! { #func_t<#args, #r> }
        }
        PlannedTy::Json | PlannedTy::ConcreteUnion { .. } | PlannedTy::Any => {
            rt_ty(root, style, "Any")
        }
    }
}

fn render_rooted_ty_inner(
    root: &TokenStream,
    style: RenderStyle<'_>,
    ty: &PlannedTy,
    is_async: bool,
) -> TokenStream {
    match ty {
        PlannedTy::Int => quote! { i64 },
        PlannedTy::Float => quote! { f64 },
        PlannedTy::Bool => quote! { bool },
        PlannedTy::Null => quote! { () },
        PlannedTy::Never => quote! { ::core::convert::Infallible },
        PlannedTy::Enum { path, .. }
        | PlannedTy::LiteralEnum(path)
        | PlannedTy::LiteralUnit(path) => render_type_path(root, path),
        PlannedTy::TypeHandle => {
            let ty_t = rt_ty(root, style, if is_async { "AsyncType" } else { "Type" });
            quote! { #ty_t<'s> }
        }
        PlannedTy::Option(inner) => {
            let inner_rooted = render_rooted_ty_inner(root, style, inner, is_async);
            quote! { ::core::option::Option<#inner_rooted> }
        }
        other => {
            let root_t = rt_ty(root, style, if is_async { "AsyncRoot" } else { "Root" });
            let marker = render_marker_ty(root, style, other);
            quote! { #root_t<'s, #marker> }
        }
    }
}

/// Render a [`PlannedTy`] in its **sync rooted (`'s`)** form for sync `//rust:gc` parameters & returns.
pub(crate) fn render_rooted_ty(
    root: &TokenStream,
    style: RenderStyle<'_>,
    ty: &PlannedTy,
) -> TokenStream {
    render_rooted_ty_inner(root, style, ty, false)
}

/// Render a [`PlannedTy`] in its **async rooted (`'s`)** form (`AsyncRoot`/`AsyncType`)
/// for `//rust:gc` + `//rust:async` parameters & returns (`NB-85`).
pub(crate) fn render_async_rooted_ty(
    root: &TokenStream,
    style: RenderStyle<'_>,
    ty: &PlannedTy,
) -> TokenStream {
    render_rooted_ty_inner(root, style, ty, true)
}

/// Render the full Rust method signature (params + return type) for a [`PlannedRustFn`].
pub(crate) fn render_trait_method_signature(
    root: &TokenStream,
    style: RenderStyle<'_>,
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
            let gc_t = rt_ty(root, style, "Gc");
            params_ts.push(quote! { gc: &mut #gc_t<'s> });
        }
        CallMode::GcAsync => {
            let cx_t = rt_ty(root, style, "AsyncCx");
            params_ts.push(quote! { cx: &mut #cx_t<'s> });
        }
        CallMode::OwnedSync { .. } | CallMode::OwnedAsync => {}
    }
    if is_gc {
        let ty_t = if is_async {
            rt_ty(root, style, "AsyncType")
        } else {
            rt_ty(root, style, "Type")
        };
        for (idx, tp) in func.type_param_names.iter().enumerate() {
            let tp_ident = rust_ident(&format!("type_param_{}_{}", idx, tp.to_ascii_lowercase()));
            params_ts.push(quote! { #tp_ident: #ty_t<'s> });
        }
    }
    for param in &func.params {
        let p_ident = rust_ident(&param.name);
        let p_ty = match func.mode {
            CallMode::OwnedSync { .. } => {
                render_owned_param_ty(root, style, rc_render, ParamMode::SyncTopLevel, &param.ty)
            }
            CallMode::OwnedAsync => {
                let pm = if style.is_stdlib {
                    ParamMode::Nested
                } else {
                    ParamMode::AsyncTopLevel
                };
                render_owned_param_ty(root, style, rc_render, pm, &param.ty)
            }
            CallMode::GcSync => render_rooted_ty(root, style, &param.ty),
            CallMode::GcAsync => render_async_rooted_ty(root, style, &param.ty),
        };
        params_ts.push(quote! { #p_ident: #p_ty });
    }

    let ok_ty = if func.returns_own_rust_class {
        quote! { Self }
    } else if func.mode == CallMode::GcAsync {
        render_async_rooted_ty(root, style, &func.return_ty)
    } else if func.mode == CallMode::GcSync {
        render_rooted_ty(root, style, &func.return_ty)
    } else {
        render_owned_ty(root, style, rc_render, &func.return_ty)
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
            let e = render_owned_ty(root, style, rc_render, err_ty);
            quote! { ::core::result::Result<#ok_ty, #root::OwnedThrow<#e>> }
        }
        (CallMode::GcSync, ThrowsPlan::Single(err_ty)) => {
            let e = render_rooted_ty(root, style, err_ty);
            quote! { ::core::result::Result<#ok_ty, #root::GcThrow<'s, #e>> }
        }
        (CallMode::GcAsync, ThrowsPlan::Single(err_ty)) => {
            let e = render_async_rooted_ty(root, style, err_ty);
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

/// Whether `ty` requires structural marshaling instead of bare `__FromRawVal`/`__ToRawVal`.
pub(crate) fn needs_custom_marshal(ty: &PlannedTy) -> bool {
    match ty {
        PlannedTy::Map { .. }
        | PlannedTy::Class {
            is_rust_class: true,
            ..
        } => true,
        PlannedTy::Class { .. } | PlannedTy::ConcreteUnion { .. } => {
            ty.rust_class_params().is_some()
        }
        PlannedTy::List(inner) | PlannedTy::Option(inner) => needs_custom_marshal(inner),
        PlannedTy::Tuple(elems) => elems.len() > 2 || elems.iter().any(needs_custom_marshal),
        _ => false,
    }
}

/// How same-crate `rust class` leaves are decoded/encoded inside structural marshalers.
#[derive(Clone, Copy)]
pub(crate) enum MarshalContext<'a> {
    /// Normal non-generic `common_bindings` (no `rust class`es allowed).
    PlainCommon { bindings_root: &'a TokenStream },
    /// Inside `Owned::__from_raw_with` / `__to_raw_with` in `common_bindings`:
    /// delegates each `rust class` leaf to callback `f_i(ctx, val)`.
    GenericCommon {
        bindings_root: &'a TokenStream,
        rc_callbacks: &'a BTreeMap<TypePath, proc_macro2::Ident>,
    },
    /// Inside `glue_<crate>`: concrete `user_root` and `bindings_root` are known.
    Glue {
        bindings_root: &'a TokenStream,
        user_root: &'a TokenStream,
        is_stdlib: bool,
    },
}

impl<'a> MarshalContext<'a> {
    fn bindings_root(self) -> &'a TokenStream {
        match self {
            Self::PlainCommon { bindings_root }
            | Self::GenericCommon { bindings_root, .. }
            | Self::Glue { bindings_root, .. } => bindings_root,
        }
    }
}

/// Render an expression decoding `raw_expr: RawVal` into an owned Rust value of `ty`.
pub(crate) fn render_from_raw_expr(
    ty: &PlannedTy,
    mctx: MarshalContext<'_>,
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
        } => match mctx {
            MarshalContext::PlainCommon { .. } => {
                unreachable!("rust class reached PlainCommon from_raw: {path:?}")
            }
            MarshalContext::GenericCommon { rc_callbacks, .. } => {
                let cb = &rc_callbacks[path];
                quote! { #cb(#ctx_expr, #raw_expr) }
            }
            MarshalContext::Glue { user_root, .. } => {
                let cls_path = render_type_path(user_root, path);
                quote! {
                    unsafe { ::baml_native_rt::__glue::share_rust_class::<#cls_path>(#raw_expr) }
                }
            }
        },
        PlannedTy::Class { path, .. } | PlannedTy::ConcreteUnion { path, .. }
            if let Some((params, _)) = ty.rust_class_params() =>
        {
            match mctx {
                MarshalContext::PlainCommon { .. } => {
                    unreachable!("generic Owned type reached PlainCommon from_raw: {path:?}")
                }
                MarshalContext::GenericCommon {
                    bindings_root,
                    rc_callbacks,
                } => {
                    let p = render_owned_path(bindings_root, ty, path);
                    let cb_args = params.iter().map(|rc| {
                        let cb = &rc_callbacks[rc];
                        quote! { &#cb }
                    });
                    quote! {
                        unsafe { #p::__from_raw_with(#ctx_expr, #raw_expr, #(#cb_args),*) }
                    }
                }
                MarshalContext::Glue {
                    bindings_root,
                    user_root,
                    is_stdlib: _,
                } => {
                    let p = render_owned_path(bindings_root, ty, path);
                    let cb_args = params.iter().map(|rc| {
                    let cls_path = render_type_path(user_root, rc);
                    quote! {
                        |__rc_ctx, __rc_raw| {
                            let _ = __rc_ctx;
                            unsafe { ::baml_native_rt::__glue::share_rust_class::<#cls_path>(__rc_raw) }
                        }
                    }
                });
                    quote! {
                        unsafe { #p::__from_raw_with(#ctx_expr, #raw_expr, #(#cb_args),*) }
                    }
                }
            }
        }
        PlannedTy::Map { key, value } => {
            let k = render_from_raw_expr(key, mctx, &c, &r);
            let v = render_from_raw_expr(value, mctx, &c, &r);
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
            let inner_expr = render_from_raw_expr(inner, mctx, &c, &r);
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
            let inner_expr = render_from_raw_expr(inner, mctx, ctx_expr, &r);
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
                let e0 = render_from_raw_expr(&elems[0], mctx, ctx_expr, &r);
                quote! {
                    {
                        let __tup = #raw_expr;
                        let __raw = unsafe { ::baml_native_rt::__glue::tuple_get(__tup, 0usize) };
                        (#e0,)
                    }
                }
            } else {
                let items = elems.iter().enumerate().map(|(i, e)| {
                    let e_expr = render_from_raw_expr(e, mctx, ctx_expr, &r);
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
pub(crate) fn render_baml_type_expr(
    ty: &PlannedTy,
    bindings_root: &TokenStream,
    ctx_expr: &TokenStream,
) -> TokenStream {
    let g = quote! { ::baml_native_rt::__glue };
    match ty {
        PlannedTy::Class { symbol_name, .. } | PlannedTy::Enum { symbol_name, .. }
            if !symbol_name.is_empty() =>
        {
            let sym = rust_ident(symbol_name);
            let ctor = if matches!(ty, PlannedTy::Enum { .. }) {
                quote! { type_enum }
            } else {
                quote! { type_class }
            };
            quote! {{
                unsafe extern "C" { static #sym: *const u8; }
                unsafe { #g::#ctor(#ctx_expr, #sym) }
            }}
        }
        PlannedTy::ConcreteUnion { path, .. } => {
            let union_path = render_type_path(bindings_root, path);
            if let Some((params, _)) = ty.rust_class_params() {
                // What it holds makes no difference to its BAML type.
                let args = params.iter().map(|_| quote! { () });
                return quote! { unsafe { #union_path::<#(#args),*>::__baml_type(#ctx_expr) } };
            }
            quote! {
                unsafe {
                    <#union_path as #g::__ToRawVal<::baml_native_rt::BamlCtx>>::baml_type(#ctx_expr)
                }
            }
        }
        PlannedTy::List(inner) | PlannedTy::Option(inner) => {
            let inner_ty = render_baml_type_expr(inner, bindings_root, &quote! { __ctx });
            let ctor = if matches!(ty, PlannedTy::List(_)) {
                quote! { type_list }
            } else {
                quote! { type_optional }
            };
            quote! {{
                let __ctx = #ctx_expr;
                let __inner = #inner_ty;
                unsafe { #g::#ctor(__ctx, __inner) }
            }}
        }
        PlannedTy::Map { key, value } => {
            let k_ty = render_baml_type_expr(key, bindings_root, &quote! { __ctx });
            let v_ty = render_baml_type_expr(value, bindings_root, &quote! { __ctx });
            quote! {{
                let __ctx = #ctx_expr;
                let _g = unsafe { #g::RootMarkGuard::enter(__ctx) };
                let __kt = #k_ty;
                let __sk = unsafe { #g::push_root_raw(__ctx, __kt) };
                let __vt = #v_ty;
                let __sv = unsafe { #g::push_root_raw(__ctx, __vt) };
                unsafe { #g::type_map(__ctx, #g::get_root_raw(__ctx, __sk), #g::get_root_raw(__ctx, __sv)) }
            }}
        }
        PlannedTy::Tuple(elems) => {
            let slots: Vec<_> = (0..elems.len())
                .map(|i| rust_ident(&format!("__ts{i}")))
                .collect();
            let pushes = elems.iter().zip(&slots).map(|(e, si)| {
                let et = render_baml_type_expr(e, bindings_root, &quote! { __ctx });
                quote! {
                    let __tv = #et;
                    let #si = unsafe { #g::push_root_raw(__ctx, __tv) };
                }
            });
            let reads = slots
                .iter()
                .map(|si| quote! { unsafe { #g::get_root_raw(__ctx, #si) } });
            quote! {{
                let __ctx = #ctx_expr;
                let _g = unsafe { #g::RootMarkGuard::enter(__ctx) };
                #(#pushes)*
                let __elem_tys = [#(#reads),*];
                unsafe { #g::type_tuple(__ctx, &__elem_tys) }
            }}
        }
        _ => {
            let prim = match ty {
                PlannedTy::Null => quote! { PRIM_NULL },
                PlannedTy::Bool => quote! { PRIM_BOOL },
                PlannedTy::Int => quote! { PRIM_INT },
                PlannedTy::Float => quote! { PRIM_FLOAT },
                PlannedTy::String => quote! { PRIM_STRING },
                PlannedTy::Uint8Array => quote! { PRIM_BYTES },
                PlannedTy::Bigint => quote! { PRIM_BIGINT },
                PlannedTy::TypeHandle => quote! { PRIM_TYPE },
                PlannedTy::Never => quote! { PRIM_NEVER },
                _ => quote! { PRIM_UNKNOWN },
            };
            quote! { unsafe { #g::type_prim(#ctx_expr, #g::#prim) } }
        }
    }
}

/// Render an expression encoding `val_expr` of owned Rust type `ty` into a `RawVal`.
pub(crate) fn render_to_raw_expr(
    ty: &PlannedTy,
    mctx: MarshalContext<'_>,
    ctx_expr: &TokenStream,
    val_expr: &TokenStream,
) -> TokenStream {
    render_to_raw_expr_inner(ty, mctx, false, ctx_expr, val_expr)
}

fn render_to_raw_expr_inner(
    ty: &PlannedTy,
    mctx: MarshalContext<'_>,
    in_container: bool,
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
        } => match mctx {
            MarshalContext::PlainCommon { .. } => {
                unreachable!("rust class reached PlainCommon to_raw: {path:?}")
            }
            MarshalContext::GenericCommon { rc_callbacks, .. } => {
                let cb = &rc_callbacks[path];
                quote! { #cb(#ctx_expr, #val_expr) }
            }
            MarshalContext::Glue {
                user_root,
                is_stdlib,
                ..
            } => {
                let cls_path = render_type_path(user_root, path);
                let cls_sym = rust_ident(symbol_name);
                if in_container && !is_stdlib {
                    quote! {
                        {
                            unsafe extern "C" {
                                static #cls_sym: *const u8;
                            }
                            let __rc_val: ::std::sync::Arc<#cls_path> = #val_expr;
                            unsafe {
                                ::baml_native_rt::__glue::box_rust_class_arc_by_class(
                                    #ctx_expr,
                                    #cls_sym,
                                    __rc_val,
                                )
                            }
                        }
                    }
                } else {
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
            }
        },
        PlannedTy::Class { path, .. } | PlannedTy::ConcreteUnion { path, .. }
            if let Some((params, symbols)) = ty.rust_class_params() =>
        {
            match mctx {
                MarshalContext::PlainCommon { .. } => {
                    unreachable!("generic Owned type reached PlainCommon to_raw: {path:?}")
                }
                MarshalContext::GenericCommon { rc_callbacks, .. } => {
                    let cb_args = params.iter().map(|rc| {
                        let cb = &rc_callbacks[rc];
                        quote! { &#cb }
                    });
                    quote! {
                        unsafe { (#val_expr).__to_raw_with(#ctx_expr, #(#cb_args),*) }
                    }
                }
                MarshalContext::Glue { user_root, .. } => {
                    let cb_args = params.iter().zip(symbols).map(|(rc, sym)| {
                        let cls_path = render_type_path(user_root, rc);
                        let cls_sym = rust_ident(sym);
                        quote! {
                            |__rc_ctx, __rc_val: ::std::sync::Arc<#cls_path>| {
                                unsafe extern "C" {
                                    static #cls_sym: *const u8;
                                }
                                unsafe {
                                    ::baml_native_rt::__glue::box_rust_class_arc_by_class(
                                        __rc_ctx,
                                        #cls_sym,
                                        __rc_val,
                                    )
                                }
                            }
                        }
                    });
                    quote! {
                        unsafe { (#val_expr).__to_raw_with(#ctx_expr, #(#cb_args),*) }
                    }
                }
            }
        }
        PlannedTy::Map { key, value } => {
            let k = render_to_raw_expr_inner(key, mctx, true, &c, &v);
            let val = render_to_raw_expr_inner(value, mctx, true, &c, &v);
            let k_ty = render_baml_type_expr(key, mctx.bindings_root(), &c);
            let v_ty = render_baml_type_expr(value, mctx.bindings_root(), &c);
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
            let inner_expr = render_to_raw_expr_inner(inner, mctx, true, &c, &v);
            let inner_ty = render_baml_type_expr(inner, mctx.bindings_root(), &c);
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
            let inner_expr = render_to_raw_expr_inner(inner, mctx, true, ctx_expr, &v);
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
                    let ty_expr = render_baml_type_expr(e, mctx.bindings_root(), &quote! { __ctx });
                    quote! {
                        let __tv = #ty_expr;
                        let #tsi = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __tv) };
                    }
                });
                let push_stmts = elems.iter().enumerate().map(|(i, e)| {
                    let ei = &elem_idents[i];
                    let si = &slot_idents[i];
                    let conv =
                        render_to_raw_expr_inner(e, mctx, true, &quote! { __ctx }, &quote! { #ei });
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

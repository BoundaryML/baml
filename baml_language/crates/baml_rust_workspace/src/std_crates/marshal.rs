//! Expressions that turn BAML values into owned Rust values and back.
//!
//! `baml_native_rt` converts most types by itself, with `__FromRawVal` and
//! `__ToRawVal`. The rest is written out here.

use proc_macro2::TokenStream;
use quote::quote;

use super::{
    plan::StdTy,
    types::{locals, rust_class},
};
use crate::ident::rust_ident;

/// Whether `baml_native_rt` cannot convert the type by itself.
pub(super) fn is_written_out(ty: &StdTy) -> bool {
    match ty {
        StdTy::Map(..) | StdTy::Class { is_rust: true, .. } => true,
        StdTy::List(inner) | StdTy::Option(inner) => is_written_out(inner),
        StdTy::Tuple(elements) => elements.len() > 2 || elements.iter().any(is_written_out),
        _ => false,
    }
}

/// The Rust value of `raw`.
pub(super) fn from_raw(ty: &StdTy, ctx: &TokenStream, raw: &TokenStream) -> TokenStream {
    if !is_written_out(ty) {
        return quote! { unsafe { ::baml_native_rt::__glue::__FromRawVal::from_raw(#ctx, #raw) } };
    }
    match ty {
        StdTy::Map(key, value) => {
            let key = from_raw(key, &quote! { __ctx }, &quote! { __raw });
            let value = from_raw(value, &quote! { __ctx }, &quote! { __raw });
            quote! {
                unsafe {
                    ::baml_native_rt::__glue::take_map_with(
                        #ctx,
                        #raw,
                        |__ctx, __raw| #key,
                        |__ctx, __raw| #value,
                    )
                }
            }
        }
        StdTy::Tuple(elements) => {
            let elements = elements.iter().enumerate().map(|(index, ty)| {
                let element = from_raw(ty, ctx, &quote! { __raw });
                quote! {
                    {
                        let __raw = unsafe { ::baml_native_rt::__glue::tuple_get(__tup, #index) };
                        #element
                    }
                }
            });
            quote! {
                {
                    let __tup = #raw;
                    (#(#elements),*)
                }
            }
        }
        _ => unimplemented!("reading {ty:?} from BAML"),
    }
}

/// The BAML value of `value`.
pub(super) fn to_raw(ty: &StdTy, ctx: &TokenStream, value: &TokenStream) -> TokenStream {
    if !is_written_out(ty) {
        return quote! { unsafe { ::baml_native_rt::__glue::__ToRawVal::to_raw(#value, #ctx) } };
    }
    let inner_ctx = quote! { __ctx };
    match ty {
        StdTy::Class { path, symbol, .. } => {
            let class = rust_class(path);
            let symbol = rust_ident(symbol);
            quote! {
                {
                    unsafe extern "C" {
                        static #symbol: *const u8;
                    }
                    let __rc_val: #class = #value;
                    unsafe {
                        ::baml_native_rt::__glue::box_rust_class_by_class(
                            #ctx,
                            #symbol,
                            __rc_val,
                        )
                    }
                }
            }
        }
        StdTy::Map(key, value_ty) => {
            let from_key = to_raw(key, &inner_ctx, &quote! { __val });
            let from_value = to_raw(value_ty, &inner_ctx, &quote! { __val });
            let key_ty = baml_type(key);
            let value_ty = baml_type(value_ty);
            quote! {
                {
                    let __ctx = #ctx;
                    let __entries = #value;
                    let _root_guard = unsafe { ::baml_native_rt::__glue::RootMarkGuard::enter(__ctx) };
                    let __kt = #key_ty;
                    let __sk = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __kt) };
                    let __vt = #value_ty;
                    let __sv = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __vt) };
                    let __kt_live = unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, __sk) };
                    let __vt_live = unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, __sv) };
                    unsafe {
                        ::baml_native_rt::__glue::alloc_map_typed_with(
                            __ctx,
                            __kt_live,
                            __vt_live,
                            __entries,
                            |__ctx, __val| #from_key,
                            |__ctx, __val| #from_value,
                        )
                    }
                }
            }
        }
        StdTy::Tuple(elements) => {
            let names = locals("__t", elements.len());
            let slots = locals("__s", elements.len());
            let type_slots = locals("__ts", elements.len());
            let types = elements.iter().map(baml_type);
            let values = elements
                .iter()
                .zip(&names)
                .map(|(ty, name)| to_raw(ty, &inner_ctx, &quote! { #name }));
            quote! {
                {
                    let __ctx = #ctx;
                    let (#(#names),*) = #value;
                    let _root_guard = unsafe { ::baml_native_rt::__glue::RootMarkGuard::enter(__ctx) };
                    #(
                        let __tv = #types;
                        let #type_slots = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __tv) };
                    )*
                    #(
                        let __v = #values;
                        let #slots = unsafe { ::baml_native_rt::__glue::push_root_raw(__ctx, __v) };
                    )*
                    let __elem_tys = [#(unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, #type_slots) }),*];
                    let __elems = [#(unsafe { ::baml_native_rt::__glue::get_root_raw(__ctx, #slots) }),*];
                    unsafe { ::baml_native_rt::__glue::alloc_tuple_typed(__ctx, &__elem_tys, &__elems) }
                }
            }
        }
        _ => unimplemented!("giving {ty:?} to BAML"),
    }
}

/// The BAML type of an element of a map or tuple.
fn baml_type(ty: &StdTy) -> TokenStream {
    let primitive = match ty {
        StdTy::Int => "PRIM_INT",
        StdTy::String => "PRIM_STRING",
        StdTy::Class { symbol, .. } => {
            let symbol = rust_ident(symbol);
            return quote! {{
                unsafe extern "C" { static #symbol: *const u8; }
                unsafe { ::baml_native_rt::__glue::type_class(__ctx, #symbol) }
            }};
        }
        StdTy::Option(inner) => {
            let inner = baml_type(inner);
            return quote! {{
                let __ctx = __ctx;
                let __inner = #inner;
                unsafe { ::baml_native_rt::__glue::type_optional(__ctx, __inner) }
            }};
        }
        _ => unimplemented!("a map or tuple with {ty:?}"),
    };
    let primitive = rust_ident(primitive);
    quote! { unsafe { ::baml_native_rt::__glue::type_prim(__ctx, ::baml_native_rt::__glue::#primitive) } }
}

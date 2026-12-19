#![allow(
    non_snake_case,
    non_camel_case_types,
    dead_code,
    unused_imports,
    unused_variables,
    unused_unsafe,
    unsafe_code,
    unreachable_pub,
    clippy::all,
    clippy::pedantic,
    clippy::empty_structs_with_brackets,
    clippy::redundant_clone
)]
use ::baml_native_rt::{__glue, __glue::RawVal, BamlCtx};
impl ::baml_native_rt::RustClassBacking for crate::sap::_ParseCache {
    type Marker = crate::bindings::sap::_ParseCache::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_sap_19__unew_uparse_ucache(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let ty_val_0 = __glue::root_type(&gc, __glue::arg(argv, 0usize));
            let res =
                <crate::Natives as crate::bindings::sap::Rust>::_new_parse_cache(&mut gc, ty_val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_sap_15__ureads_ushapes(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let ty_val_0 = __glue::root_type(&gc, __glue::arg(argv, 0usize));
            let res =
                <crate::Natives as crate::bindings::sap::Rust>::_reads_shapes(&mut gc, ty_val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_sap_6_coerce(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let ty_val_0 = __glue::root_type_async(&cx, __glue::arg(argv, 1usize));
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 0usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::sap::Rust>::coerce(&mut cx, ty_val_0, val_0)
                        .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_sap_12__uParseCache_14__uparse_ufinal(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let this_arc: ::std::sync::Arc<crate::sap::_ParseCache> =
                    __glue::share_rust_class(__glue::arg(argv, 0usize));
                let ty_val_0 = __glue::root_type_async(&cx, __glue::arg(argv, 2usize));
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                async move {
                    let mut cx = cx;
                    <crate::sap::_ParseCache as crate::bindings::sap::_ParseCache::Rust>::_parse_final(
                                    &*this_arc,
                                    &mut cx,
                                    ty_val_0,
                                    val_0,
                                )
                                .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_sap_12__uParseCache_16__uparse_upartial(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let this_arc: ::std::sync::Arc<crate::sap::_ParseCache> =
                    __glue::share_rust_class(__glue::arg(argv, 0usize));
                let ty_val_0 = __glue::root_type_async(&cx, __glue::arg(argv, 2usize));
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                async move {
                    let mut cx = cx;
                    <crate::sap::_ParseCache as crate::bindings::sap::_ParseCache::Rust>::_parse_partial(
                                    &*this_arc,
                                    &mut cx,
                                    ty_val_0,
                                    val_0,
                                )
                                .await
                }
            })
        })
    }
}

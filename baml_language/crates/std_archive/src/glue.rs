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
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_7_archive_7_extract(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            let val_2 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 2usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::archive::Rust>::extract(val_0, val_1, val_2)
                    .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_7_archive_10_read_ufile(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            let val_2 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 2usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::archive::Rust>::read_file(val_0, val_1, val_2)
                    .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_7_archive_7_entries(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::archive::Rust>::entries(val_0, val_1).await
            })
        })
    }
}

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
pub extern "C" fn __baml_rust_F_4_baml_1_4_time_16_system_utimezone(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::time::Rust>::system_timezone().await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_time_16__utz_uoffset_uat(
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
            __glue::spawn_owned_async(ctx, async move {
                <crate::Natives as crate::bindings::time::Rust>::_tz_offset_at(val_0, val_1).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_time_17__utz_uto_uinstant(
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
                <crate::Natives as crate::bindings::time::Rust>::_tz_to_instant(val_0, val_1, val_2)
                    .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_time_7_Instant_3_now(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_owned_async(ctx, async move {
                <crate::Natives as crate::bindings::time::Instant::Rust>::now().await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_time_7_Instant_5_parse(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res =
                <crate::Natives as crate::bindings::time::Instant::Rust>::parse(&mut gc, val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_time_13_ZonedDateTime_5_parse(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::time::ZonedDateTime::Rust>::parse(
                &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}

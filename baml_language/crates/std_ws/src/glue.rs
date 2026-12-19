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
impl ::baml_native_rt::RustClassBacking for crate::ws::WebSocket {
    type Marker = crate::bindings::ws::WebSocket::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_ws_9__uconnect(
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
                ::baml_native_rt::__glue::take_map_with(
                    ctx,
                    __glue::arg(argv, 1usize),
                    |__ctx, __raw| unsafe {
                        ::baml_native_rt::__glue::__FromRawVal::from_raw(__ctx, __raw)
                    },
                    |__ctx, __raw| unsafe {
                        ::baml_native_rt::__glue::__FromRawVal::from_raw(__ctx, __raw)
                    },
                )
            };
            let val_2 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 2usize))
            };
            __glue::spawn_owned_async_result_with(
                ctx,
                async move {
                    <crate::Natives as crate::bindings::ws::Rust>::_connect(val_0, val_1, val_2)
                        .await
                },
                |__ctx, __val| {
                    unsafe extern "C" {
                        static __baml_class_4_baml_1_2_ws_9_WebSocket: *const u8;
                    }
                    let __rc_val: crate::ws::WebSocket = __val;
                    unsafe {
                        ::baml_native_rt::__glue::box_rust_class_by_class(
                            __ctx,
                            __baml_class_4_baml_1_2_ws_9_WebSocket,
                            __rc_val,
                        )
                    }
                },
            )
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_ws_18__uaccept_uupgraded(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 0usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::ws::Rust>::_accept_upgraded(&mut cx, val_0)
                        .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_2_ws_9_WebSocket_4_send(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let this_arc: ::std::sync::Arc<crate::ws::WebSocket> =
                    __glue::share_rust_class(__glue::arg(argv, 0usize));
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                async move {
                    let mut cx = cx;
                    <crate::ws::WebSocket as crate::bindings::ws::WebSocket::Rust>::send(
                        &*this_arc, &mut cx, val_0,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_2_ws_9_WebSocket_4_next(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let this_arc: ::std::sync::Arc<crate::ws::WebSocket> =
                    __glue::share_rust_class(__glue::arg(argv, 0usize));
                async move {
                    let mut cx = cx;
                    <crate::ws::WebSocket as crate::bindings::ws::WebSocket::Rust>::next(
                        &*this_arc, &mut cx,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_2_ws_9_WebSocket_5_close(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::ws::WebSocket> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 2usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::ws::WebSocket as crate::bindings::ws::WebSocket::Rust>::close(
                    &*this_arc, val_0, val_1,
                )
                .await
            })
        })
    }
}

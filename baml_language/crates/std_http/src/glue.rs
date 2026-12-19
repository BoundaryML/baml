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
impl ::baml_native_rt::RustClassBacking for crate::http::_ResponseBody {
    type Marker = crate::bindings::http::_ResponseBody::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::http::_SseState {
    type Marker = crate::bindings::http::_SseState::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::http::_ServerState {
    type Marker = crate::bindings::http::_ServerState::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::http::_TlsKeys {
    type Marker = crate::bindings::http::_TlsKeys::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::http::_Upgraded {
    type Marker = crate::bindings::http::_Upgraded::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_http_7__ufetch(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 0usize));
                let val_1 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                let val_2 = __glue::root_async(&cx, __glue::arg(argv, 2usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::http::Rust>::_fetch(
                        &mut cx, val_0, val_1, val_2,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_http_6__usend(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 0usize));
                let val_1 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                let val_2 = __glue::root_async(&cx, __glue::arg(argv, 2usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::http::Rust>::_send(
                        &mut cx, val_0, val_1, val_2,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_http_11__usend_usse(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 0usize));
                let val_1 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                let val_2 = __glue::root_async(&cx, __glue::arg(argv, 2usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::http::Rust>::_send_sse(
                        &mut cx, val_0, val_1, val_2,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_8_Response_3_new(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::take_owned(ctx, __glue::arg(argv, 0usize));
                let val_1 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                let val_2 = __glue::root_async(&cx, __glue::arg(argv, 2usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::http::Response::Rust>::new(
                        &mut cx, val_0, val_1, val_2,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_8_Response_14_new_ustreaming(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::take_owned(ctx, __glue::arg(argv, 0usize));
                let val_1 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::http::Response::Rust>::new_streaming(
                        &mut cx, val_0, val_1,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_6_Server_4_bind(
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
                    <crate::Natives as crate::bindings::http::Server::Rust>::bind(&mut cx, val_0)
                        .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_6_Server_7__userve(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 0usize));
                let val_1 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                let val_2 = __glue::root_async(&cx, __glue::arg(argv, 2usize));
                let val_3 = __glue::root_async(&cx, __glue::arg(argv, 3usize));
                let val_4 = __glue::root_opt_async(&cx, __glue::arg(argv, 4usize));
                let val_5 = __glue::take_owned(ctx, __glue::arg(argv, 5usize));
                let val_6 = __glue::root_async(&cx, __glue::arg(argv, 6usize));
                let val_7 = __glue::take_owned(ctx, __glue::arg(argv, 7usize));
                let val_8 = __glue::take_owned(ctx, __glue::arg(argv, 8usize));
                let val_9 = __glue::take_owned(ctx, __glue::arg(argv, 9usize));
                let val_10 = __glue::take_owned(ctx, __glue::arg(argv, 10usize));
                let val_11 = __glue::root_async(&cx, __glue::arg(argv, 11usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::http::Server::Rust>::_serve(
                        &mut cx, val_0, val_1, val_2, val_3, val_4, val_5, val_6, val_7, val_8,
                        val_9, val_10, val_11,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_9_TlsConfig_5__unew(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 0usize));
                let val_1 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                let val_2 = __glue::take_owned(ctx, __glue::arg(argv, 2usize));
                let val_3 = __glue::root_async(&cx, __glue::arg(argv, 3usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::http::TlsConfig::Rust>::_new(
                        &mut cx, val_0, val_1, val_2, val_3,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_14__uResponseBody_4_text(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::http::_ResponseBody> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::http::_ResponseBody as crate::bindings::http::_ResponseBody::Rust>::text(
                    &*this_arc,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_14__uResponseBody_5_bytes(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::http::_ResponseBody> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::http::_ResponseBody as crate::bindings::http::_ResponseBody::Rust>::bytes(
                    &*this_arc,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_14__uResponseBody_5_write(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::http::_ResponseBody> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::http::_ResponseBody as crate::bindings::http::_ResponseBody::Rust>::write(
                    &*this_arc, val_0,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_14__uResponseBody_3_end(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::http::_ResponseBody> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::http::_ResponseBody as crate::bindings::http::_ResponseBody::Rust>::end(
                    &*this_arc,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_10__uSseState_4_next(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::http::_SseState> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::http::_SseState as crate::bindings::http::_SseState::Rust>::next(&*this_arc)
                    .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_http_10__uSseState_5_close(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::http::_SseState> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async(ctx, async move {
                <crate::http::_SseState as crate::bindings::http::_SseState::Rust>::close(
                    &*this_arc,
                )
                .await
            })
        })
    }
}

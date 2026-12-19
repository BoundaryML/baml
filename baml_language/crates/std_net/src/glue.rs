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
impl ::baml_native_rt::RustClassBacking for crate::net::TcpStream {
    type Marker = crate::bindings::net::TcpStream::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::net::TcpListener {
    type Marker = crate::bindings::net::TcpListener::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::net::UdpSocket {
    type Marker = crate::bindings::net::UdpSocket::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_11_TcpListener_4_bind(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            unsafe extern "C" {
                static __baml_class_4_baml_1_3_net_11_TcpListener: *const u8;
            }
            __glue::spawn_rust_class_async_result_by_class(
                ctx,
                __baml_class_4_baml_1_3_net_11_TcpListener,
                async move {
                    <crate::net::TcpListener as crate::bindings::net::TcpListener::Rust>::bind(
                        val_0,
                    )
                    .await
                },
            )
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_11_TcpListener_6_accept(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::net::TcpListener> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result_with(
                ctx,
                async move {
                    <crate::net::TcpListener as crate::bindings::net::TcpListener::Rust>::accept(
                        &*this_arc,
                    )
                    .await
                },
                |__ctx, __val| {
                    unsafe extern "C" {
                        static __baml_class_4_baml_1_3_net_9_TcpStream: *const u8;
                    }
                    let __rc_val: crate::net::TcpStream = __val;
                    unsafe {
                        ::baml_native_rt::__glue::box_rust_class_by_class(
                            __ctx,
                            __baml_class_4_baml_1_3_net_9_TcpStream,
                            __rc_val,
                        )
                    }
                },
            )
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_11_TcpListener_11_local_uaddr(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::net::TcpListener> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::net::TcpListener as crate::bindings::net::TcpListener::Rust>::local_addr(
                    &*this_arc,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_11_TcpListener_5_close(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::net::TcpListener> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::net::TcpListener as crate::bindings::net::TcpListener::Rust>::close(
                    &*this_arc,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_9_TcpStream_9__uconnect(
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
            unsafe extern "C" {
                static __baml_class_4_baml_1_3_net_9_TcpStream: *const u8;
            }
            __glue::spawn_rust_class_async_result_by_class(
                ctx,
                __baml_class_4_baml_1_3_net_9_TcpStream,
                async move {
                    <crate::net::TcpStream as crate::bindings::net::TcpStream::Rust>::_connect(
                        val_0, val_1,
                    )
                    .await
                },
            )
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_9_TcpStream_6__uread(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::net::TcpStream> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::net::TcpStream as crate::bindings::net::TcpStream::Rust>::_read(
                    &*this_arc, val_0,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_9_TcpStream_13__uwrite_usome(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::net::TcpStream> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::net::TcpStream as crate::bindings::net::TcpStream::Rust>::_write_some(
                    &*this_arc, val_0,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_9_TcpStream_5_close(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::net::TcpStream> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::net::TcpStream as crate::bindings::net::TcpStream::Rust>::close(&*this_arc)
                    .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_9_UdpSocket_4_bind(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            unsafe extern "C" {
                static __baml_class_4_baml_1_3_net_9_UdpSocket: *const u8;
            }
            __glue::spawn_rust_class_async_result_by_class(
                ctx,
                __baml_class_4_baml_1_3_net_9_UdpSocket,
                async move {
                    <crate::net::UdpSocket as crate::bindings::net::UdpSocket::Rust>::bind(val_0)
                        .await
                },
            )
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_9_UdpSocket_11_local_uaddr(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::net::UdpSocket> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::net::UdpSocket as crate::bindings::net::UdpSocket::Rust>::local_addr(
                    &*this_arc,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_9_UdpSocket_10__usend_uto(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::net::UdpSocket> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 2usize))
            };
            let val_2 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 3usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::net::UdpSocket as crate::bindings::net::UdpSocket::Rust>::_send_to(
                    &*this_arc, val_0, val_1, val_2,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_9_UdpSocket_12__urecv_ufrom(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::net::UdpSocket> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::net::UdpSocket as crate::bindings::net::UdpSocket::Rust>::_recv_from(
                    &*this_arc, val_0,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_net_9_UdpSocket_5_close(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::net::UdpSocket> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::net::UdpSocket as crate::bindings::net::UdpSocket::Rust>::close(&*this_arc)
                    .await
            })
        })
    }
}
